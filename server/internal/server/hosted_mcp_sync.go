package server

import (
	"context"
	"fmt"
	"regexp"
	"strings"
)

// The sync tools ask the account's running Orka apps to sync and, once the
// operator names a published thencee package, give the assistant a command
// that syncs its own machine.
const (
	hostedMCPSyncTool       = "sync"
	hostedMCPSyncStatusTool = "get_sync_status"
	// syncOnline matches presence: an app that heartbeated within it is running.
	syncOnline      = "3 minutes"
	syncHourlyLimit = 30
	// syncConflictLimit bounds the conflicts get_sync_status lists per project.
	syncConflictLimit = 20
)

// sync asks the user's devices to act, so it isn't read-only and only a
// connection with write access lists it.
var hostedMCPSyncToolDefinition = func() Object {
	tool := hostedMCPTool(hostedMCPSyncTool, "Ask this account's running Orka apps to sync now and, when the server offers one, get a thencee command that syncs the machine you run on. Omit projectId to sync every project this connection can use. Asking changes nothing that is shared: each app shares only what its settings share, and a consumer's sync only downloads. Check results with get_sync_status.", Object{
		"projectId": Object{"type": "string", "description": "A project ID from list_projects. Omit it to sync every project this connection can use."},
		"full":      Object{"type": "boolean", "description": "Ask for a full sync instead of only what changed."},
	})
	object(tool["annotations"])["readOnlyHint"] = false
	return tool
}()

// get_sync_status only reads, so every connection lists it, like the other base tools.
var hostedMCPSyncStatusToolDefinition = hostedMCPTool(hostedMCPSyncStatusTool,
	"Report this account's sync: each Orka app and thencee machine with its latest run and recent sync requests, and for each project this connection can use, your role, open session conflicts, pending reviews and held memories. It also lists the receipts of your latest uploads: kept, merged, held, dropped or rejected. Roles can change, so rely on the latest result.", Object{
		"projectId": Object{"type": "string", "description": "A project ID from list_projects. Omit it for every project this connection can use."},
	})

// thenceePackage matches an npm package name with an optional version, range
// or tag, such as thencee@^0.2. It has no space, quote, backquote, $, %, ! or
// backslash, so double quotes keep it literal in POSIX shells, PowerShell and
// cmd.exe.
var thenceePackage = regexp.MustCompile(`^(@[a-z0-9][a-z0-9._-]*/)?[a-z0-9][a-z0-9._-]*(@[0-9A-Za-z.^~*+-]+)?$`)

// configureThenceePackage sets the npm package the sync tool's command runs.
// It stays unset until the operator names a published package, because npx
// would run whatever another publisher put under an unclaimed name.
func configureThenceePackage(settings *AuthSettings, value string) error {
	if value == "" {
		return nil
	}
	if settings.hostedMCP == nil {
		return fmt.Errorf("ORKA_THENCEE_PACKAGE requires Hosted MCP to be enabled")
	}
	if len(value) > 256 || !thenceePackage.MatchString(value) {
		return fmt.Errorf("ORKA_THENCEE_PACKAGE must be an npm package with an optional version or range, such as thencee@^0.2")
	}
	settings.hostedMCP.thenceePackage = value
	return nil
}

// offeredThenceePackage is the package thencee commands run: the one the
// operator named, while thencee can sign in. It is empty otherwise, and then
// neither the sync tool nor GET /v2/instance offers a thencee command.
func (a *API) offeredThenceePackage() string {
	if !a.cliLoginEnabled() {
		return ""
	}
	return a.Settings.hostedMCP.thenceePackage
}

// hostedMCPSync asks the account's running Orka apps to sync the connection's
// projects, or the one named. A request never publishes anything itself.
func (a *API) hostedMCPSync(ctx context.Context, grant hostedMCPGrant, input Object) (any, error) {
	parsed, err := ValidateContract("syncToolInput", input)
	if err != nil {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	input = object(parsed)
	project, projects := strings.ToLower(text(input["projectId"])), grant.projects
	if project != "" {
		if !includes(grant.projects, project) {
			return nil, &HTTPError{Status: 404, Message: "Choose a projectId returned by list_projects"}
		}
		projects = []string{project}
	}
	full := flag(input["full"])
	server, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, err
	}
	result, err := a.Store.transaction(ctx, func(q *Queries) any {
		// Serialize this account's requests across API processes. A call stores
		// its requests at one transaction time, so distinct times count calls.
		q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "sync-requests:"+grant.user)
		calls := q.One(`select count(distinct created_at) as calls from orka.sync_requests
			where user_id=$1 and connection_id=$2 and created_at>now()-interval '1 hour'`, grant.user, grant.connectionID)
		if !q.RequireCode(number(calls["calls"]) < syncHourlyLimit, 429, "sync_rate_limited", "Orka already asked your devices to sync. Check get_sync_status in a minute.") {
			return nil
		}
		// Only the Orka app heartbeats. thencee runs when asked, and the plugin's
		// operations device is no app. An app that never heartbeated is listed
		// while it was seen today, because it needs an update to be asked.
		signalled, notSignalled := []Object{}, []Object{}
		for _, device := range q.Rows(`select id,coalesce(private_name,name) as name,name as public_name,heartbeat_at,
				heartbeat_at>now()-interval '`+syncOnline+`' as online
			from orka.devices where owner=$1 and kind='desktop' and id<>$2
			and last_seen>now()-case when heartbeat_at is null then interval '24 hours' else interval '30 days' end
			order by heartbeat_at desc nulls last,last_seen desc,id limit 100`, grant.user, operationDeviceID(grant.user)) {
			entry := Object{"executorId": device["id"], "name": device["name"]}
			switch {
			case flag(device["online"]):
				entry["platform"], entry["lastHeartbeatAt"] = devicePlatform(text(device["public_name"])), device["heartbeat_at"]
				entry["requestId"] = syncRequestFor(q, grant, text(device["id"]), projects, full)
				signalled = append(signalled, entry)
			case device["heartbeat_at"] != nil:
				notSignalled = append(notSignalled, merge(entry, Object{"reason": "offline"}))
			default:
				notSignalled = append(notSignalled, merge(entry, Object{"reason": "update_required"}))
			}
		}
		// A signalled app shares what its settings share, but never as a consumer,
		// so it publishes nothing only when the account is a consumer in every
		// requested project.
		var publishes any = false
		if len(signalled) > 0 && q.One(`select 1 from orka.projects p join orka.members m on m.project_id=p.id and m.user_id=$1
			where p.id=any($2::uuid[]) and (`+knowledgeRoleColumn+`) is distinct from 'consumer' limit 1`, grant.user, projects) != nil {
			publishes = "app_settings"
		}
		return Object{"signalled": signalled, "notSignalled": notSignalled, "publishes": publishes}
	})
	if err != nil {
		return nil, err
	}
	answer := object(result)
	// thencee needs a published package and a sign-in the server accepts.
	pkg := a.offeredThenceePackage()
	available := pkg != ""
	if available {
		answer["command"] = syncCommand(pkg, server, grant.user, project, full)
	}
	_, signIn := grant.toolAccess(hostedMCPCLILoginTool)
	answer["commandAvailable"], answer["instructions"] = available, syncInstructions(available, signIn)
	return answer, nil
}

// syncRequestFor returns the device's open request that already covers this
// ask. Otherwise it stores a new request, which replaces the open requests it
// covers, so a device collects no request twice over.
func syncRequestFor(q *Queries, grant hostedMCPGrant, device string, projects []string, full bool) any {
	const open = "device_id=$1 and collected_at is null and outcome is null and expires_at>now()"
	if row := q.One(`select id from orka.sync_requests where `+open+` and $2::uuid[]<@project_ids and (full_sync or not $3)
		order by created_at desc limit 1`, device, projects, full); row != nil {
		return row["id"]
	}
	q.Exec(`update orka.sync_requests set outcome='superseded',completed_at=now() where `+open+` and project_ids<@$2::uuid[] and (not full_sync or $3)`,
		device, projects, full)
	return q.One(`insert into orka.sync_requests(device_id,project_ids,full_sync,user_id,connection_id,expires_at)
		values($1,$2,$3,$4,$5,now()+interval '10 minutes') returning id`, device, projects, full, grant.user, grant.connectionID)["id"]
}

// devicePlatform is the platform a device registered with. thencee names its
// platform, and the Orka app runs on macOS.
func devicePlatform(publicName string) string {
	for platform, name := range cliDevicePlatforms {
		if name == publicName {
			return platform
		}
	}
	return "macos"
}

// thenceeCommand starts a thencee command. npx runs the package the operator
// named without asking. A range is in double quotes, because shells such as
// zsh may read ^, ~ and * as patterns, and cmd.exe drops a ^ outside quotes.
// Without a named package, the sign-in command keeps its earlier form.
func thenceeCommand(pkg string) string {
	if pkg == "" {
		return "npx thencee"
	}
	if strings.ContainsAny(pkg, "^~*") {
		pkg = `"` + pkg + `"`
	}
	return "npx -y " + pkg
}

// syncCommand is the thencee command that syncs the assistant's machine. It
// names the server and the account, so thencee never syncs another account
// here, and asks for JSON, so thencee never stops at a question, such as
// whether to allow a changed skill script.
func syncCommand(pkg, server, user, project string, full bool) string {
	command := thenceeCommand(pkg) + " sync --json --server " + server + " --account " + user
	if project != "" {
		command += " --project " + project
	}
	if full {
		command += " --full"
	}
	return command
}

// syncInstructions tell the assistant how to finish a sync. The first 512
// characters stand alone, because some clients keep only those.
func syncInstructions(available, signIn bool) string {
	waiting := " Orka devices in `notSignalled` need the user: `offline` apps sync when they next run, and `update_required` apps need an Orka update first." +
		" A consumer's sync never publishes. Check results with `get_sync_status`."
	if !available {
		return "Orka devices listed in `signalled` sync within a minute. This server offers no command to sync the machine you run on." +
			" If no device was signalled, ask the user to open the Orka app." + waiting
	}
	login := " If it exits with code 3 and `error.code` is `sign_in_required`, call `create_cli_login` once, run the command it returns, then rerun `command`." +
		" Never paste a ticket into chat, files or commits."
	if !signIn {
		login = " If it exits with code 3 and `error.code` is `sign_in_required`, tell the user that this connection can't sign thencee in."
	}
	return "Run `command` in a shell in the user's checkout. It syncs this machine and prints JSON. Orka devices listed in `signalled` sync within a minute." +
		" If it reports `held` scripts, ask the user to run `thencee approve <skill>` in their own terminal, as each `next` says, and never approve them yourself." + login +
		" Exit code 4 means the Orka app on this machine can't run this sync, for example because it's signed in to another account." +
		" After that or any other failure, tell the user what `error.message` says and don't sign in again." +
		" If your sandbox blocks network access or writes to the home folder, ask the user to allow this command." +
		" If you can't run commands, tell the user which devices were signalled." + waiting
}

// hostedMCPSyncStatus reports the account's executors and, for each project
// the connection can use, what waits for the user. It reads what the pull
// reads, limited to the connection's data types.
func (a *API) hostedMCPSyncStatus(ctx context.Context, origin string, grant hostedMCPGrant, input Object) (any, error) {
	parsed, err := ValidateContract("syncStatusInput", input)
	if err != nil {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	selected := strings.ToLower(text(object(parsed)["projectId"]))
	if selected != "" && !includes(grant.projects, selected) {
		return nil, &HTTPError{Status: 404, Message: "Choose a projectId returned by list_projects"}
	}
	reader := Reader{a.Store, grant.user, origin}
	return a.Store.transaction(ctx, func(q *Queries) any {
		projects := []Object{}
		for _, row := range a.hostedMCPProjects(q, grant.user, grant.projects) {
			project := text(row["id"])
			if !includes(grant.projects, project) || selected != "" && project != selected {
				continue
			}
			reviews := []Object{}
			for _, request := range array(reader.listRequests(q, project, Object{"status": "pending", "limit": 50}, grant.kinds())["items"]) {
				reviews = append(reviews, Object{"requestId": field(request, "id"), "title": text(field(request, "title")), "status": field(request, "status"),
					"canReview": flag(field(request, "canReview"))})
			}
			held := 0
			if grant.allows("memory") {
				held = len(a.Store.heldMemoryIDs(q, grant.user, project))
			}
			projects = append(projects, Object{"projectId": project, "name": row["name"], "role": row["role"], "knowledgeRole": row["knowledgeRole"],
				"conflicts": a.syncConflicts(q, grant, project), "reviews": reviews, "heldMemories": held})
		}
		return Object{"checkedAt": stamp(), "executors": syncExecutors(q, grant.user), "projects": projects,
			"contributions": syncContributions(q, grant, selected)}
	})
}

// syncExecutors lists the account's Orka apps and thencee machines seen in the
// last 30 days, each with its last 5 sync requests from any connection.
func syncExecutors(q *Queries, user string) []Object {
	devices := q.Rows(`select id,coalesce(private_name,name) as name,name as public_name,kind,heartbeat_at,last_run,
			coalesce(heartbeat_at>now()-interval '`+syncOnline+`',false) as online
		from orka.devices where owner=$1 and id<>$2 and last_seen>now()-interval '30 days'
		order by heartbeat_at desc nulls last,last_seen desc,id limit 20`, user, operationDeviceID(user))
	requests := map[string][]Object{}
	// Each device reads only its newest 5 requests from its index.
	for _, row := range q.Rows(`select r.device_id,r.id,r.created_at,r.collected_at,r.completed_at,r.outcome,r.detail->>'error' as error
		from unnest($1::uuid[]) as d(id) cross join lateral
			(select * from orka.sync_requests where device_id=d.id order by created_at desc,id limit 5) r
		order by r.created_at desc,r.id`, rowIDs(devices)) {
		device := text(row["device_id"])
		requests[device] = append(requests[device], Object{"id": row["id"], "requestedAt": row["created_at"], "collectedAt": row["collected_at"],
			"completedAt": row["completed_at"], "outcome": row["outcome"], "error": row["error"]})
	}
	executors := []Object{}
	for _, device := range devices {
		recent := requests[text(device["id"])]
		if recent == nil {
			recent = []Object{}
		}
		executors = append(executors, Object{"id": device["id"], "name": device["name"], "kind": device["kind"], "platform": devicePlatform(text(device["public_name"])),
			"online": flag(device["online"]), "lastHeartbeatAt": device["heartbeat_at"], "lastRun": device["last_run"], "requests": recent})
	}
	return executors
}

// syncConflicts lists the 20 oldest open session conflicts the user can read.
// Only Go decides access, so it reads the conflicts a page at a time, oldest
// first, until 20 are readable. As in the Orka app, only the session's owner
// with publish access resolves one.
func (a *API) syncConflicts(q *Queries, grant hostedMCPGrant, project string) []Object {
	conflicts := []Object{}
	if !grant.allows("session") {
		return conflicts
	}
	if q.permissionsFor(grant.user, project) == nil {
		saved := q.pullPermissions
		defer func() { q.pullPermissions = saved }()
		q.pullPermissions = &pullPermissions{user: grant.user, project: project, resources: map[string]Object{},
			resourceRules: map[string]Object{}, memberRules: map[string]Object{}, decisions: map[accessInput]Object{}}
	}
	// A page resumes after the last conflict of the one before, in the same
	// order: dated conflicts by date, then undated ones, each by resource.
	var after, since any
	undated := false
	for {
		rows := q.Rows(`select c.resource_id,c.since,c.since is null as undated,r.payload from
				(select resource_id,min(payload->'candidate'->>'updatedAt') as since from orka.conflicts
				where project_id=$1 and not resolved group by resource_id) c
			join orka.resources r on r.project_id=$1 and r.id=c.resource_id
			where r.payload->>'deleted'='false' and
				($2::uuid is null or (c.since is null,coalesce(c.since,''),c.resource_id)>($3::boolean,$4::text,$2::uuid))
			order by c.since is null,c.since,c.resource_id limit 100`, project, after, undated, since)
		for _, row := range rows {
			resource := object(row["payload"])
			if !grant.allows(text(resource["kind"])) {
				continue
			}
			mode := text(a.Store.access(q, grant.user, project, resource)["mode"])
			if accessRanks[mode] < 1 {
				continue
			}
			conflicts = append(conflicts, Object{"resourceId": row["resource_id"], "title": text(resource["title"]), "kind": resource["kind"], "since": row["since"],
				"canResolve": text(resource["owner"]) == grant.user && mode == "publish"})
			if len(conflicts) == syncConflictLimit {
				return conflicts
			}
		}
		if len(rows) < 100 {
			return conflicts
		}
		last := rows[len(rows)-1]
		after, undated, since = last["resource_id"], flag(last["undated"]), text(last["since"])
	}
}
