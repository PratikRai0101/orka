package server

import (
	"encoding/base64"
	"net/http"
	"slices"
	"strconv"
	"strings"
	"time"
)

const (
	privateCloudPrefix          = "/v2/cloud/"
	privateCloudItemsPath       = privateCloudPrefix + "private-items"
	cloudSessionPreferencesPath = privateCloudPrefix + "session-preferences"
	privateCloudSettingsPath    = privateCloudPrefix + "private-cloud-settings"
	privateCloudProjectsPath    = privateCloudItemsPath + "/projects"
	privateCloudColumns         = `id, kind, title, revision, updated_at as "updatedAt", project_id as "projectId"`
	// Selects the items that belong to no project the caller can still open.
	privateCloudNoProject = "none"
	privateCloudAssignMax = 500
	// Advertised where Only me items are offered: an item names its project,
	// lists filter by project and audience, and the Owner can turn saving off.
	oneSpaceCapability = "oneSpace"
	// Advertised where the Only me settings hold the account's capture switch,
	// its kinds and when it saw the notice. Clients capture nothing without it.
	itemCaptureCapability          = "itemCapture"
	automaticItemCaptureCapability = "automaticItemCapture"
)

// captureKinds are the kinds automatic Only me capture saves, in the
// protocol's order (captureKind in packages/protocol/src/private-cloud.ts).
var captureKinds = []string{"session", "skill", "memory"}

type privateCloudQuery struct {
	Kind   string
	Limit  int
	Cursor string
	// The kinds the caller may read. A nil list matches no item.
	Kinds []string
	// Empty for every item, a project ID, or privateCloudNoProject.
	Project string
}

func privateCloudID(path string) string {
	id, _ := strings.CutPrefix(path, privateCloudItemsPath+"/")
	if !validUUID(id) {
		return ""
	}
	return id
}

// privateCloudDashboardRoute lists what the Dashboard may call. Its bridge
// client sends GET, POST and DELETE only, so settings change with POST.
func privateCloudDashboardRoute(method, path string) bool {
	switch path {
	case cloudSessionPreferencesPath:
		return method == http.MethodGet || method == http.MethodPut || method == http.MethodPost
	case privateCloudSettingsPath:
		return method == http.MethodGet || method == http.MethodPost
	}
	return method == http.MethodGet && path == privateCloudItemsPath ||
		(method == http.MethodGet || method == http.MethodDelete) && privateCloudID(path) != ""
}

func (a *API) privateCloudRoute(w http.ResponseWriter, r *http.Request, user, path string) (any, bool, error) {
	if path == privateCloudSettingsPath {
		result, err := a.privateCloudSettings(w, r, user)
		return result, false, err
	}
	if path == cloudSessionPreferencesPath {
		result, err := a.cloudSessionPreferences(w, r, user)
		return result, false, err
	}
	if path == teamSessionBlobsPath && r.Method == http.MethodPost && a.Settings.teamCompactSessions {
		result, err := a.stageTeamSession(w, r, user)
		return result, false, err
	}
	switch {
	case path == privateCloudItemsPath && r.Method == http.MethodGet:
		query := r.URL.Query()
		limit := 0
		if raw := query.Get("limit"); raw != "" {
			var err error
			limit, err = strconv.Atoi(raw)
			if err != nil || limit < 1 {
				return nil, false, bad("Invalid private cloud page size")
			}
		}
		kinds := cliGrantFrom(r.Context()).privateKinds(false)
		result, err := a.Store.read(r.Context(), func(q *Queries) any {
			return a.Store.privateCloudList(q, user, privateCloudQuery{Kind: query.Get("kind"), Limit: limit, Cursor: query.Get("cursor"), Project: query.Get("projectId"), Kinds: kinds})
		})
		return result, false, err
	case path == privateCloudProjectsPath && r.Method == http.MethodPost:
		raw, err := readBytes(w, r, 32_768)
		if err != nil {
			return nil, false, err
		}
		var input struct {
			ProjectID string   `json:"projectId"`
			IDs       []string `json:"ids"`
		}
		valid := decodeStrictJSON(raw, &input) && validUUID(input.ProjectID) && len(input.IDs) > 0 && len(input.IDs) <= privateCloudAssignMax
		for _, id := range input.IDs {
			valid = valid && validUUID(id)
		}
		if !valid {
			return nil, false, bad("Invalid private cloud project assignment")
		}
		result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
			return a.Store.assignPrivateCloudProject(q, user, input.ProjectID, input.IDs)
		})
		return result, false, err
	case path == privateCloudItemsPath && r.Method == http.MethodPost:
		query := r.URL.Query()
		metadata := query.Get("metadata")
		if metadata != "" && metadata != "1" {
			return nil, false, bad("Invalid private cloud metadata request")
		}
		automatic := query.Get("automatic")
		if automatic != "" && automatic != "1" {
			return nil, false, bad("Invalid automatic capture request")
		}
		raw, err := readBytes(w, r, privateCloudMaxBytes+4096)
		if err != nil {
			return nil, false, err
		}
		write, plain, requiresPreference, err := validatedPrivateCloudWrite(raw)
		if err != nil {
			if automatic == "" {
				a.Store.recordRefusal(r.Context(), user, privateUpload(write, raw, ""), err)
			}
			return nil, false, err
		}
		var captureProject *string
		if automatic == "1" {
			if write.ProjectID == nil || requiresPreference || write.ToolDetailsConsent != "" {
				return nil, false, bad("Automatic capture needs a project and readable sessions without tool details")
			}
			captureProject = write.ProjectID
		}
		compressed, err := encodePrivateCloudContent(plain)
		if err != nil {
			return nil, false, err
		}
		permitted := captureProject == nil
		result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
			permitted = captureProject == nil || requireAutomaticCapture(q, user, write.Kind)
			if !permitted {
				return nil
			}
			saved, outcome := a.Store.savePrivateCloudItem(q, user, write, plain, compressed, requiresPreference, metadata == "1", captureProject)
			if saved == nil {
				return nil
			}
			summary := a.Store.recordIntake(q, user, privateUpload(write, raw, text(saved["projectId"])), outcome)
			if query.Get("intake") == "1" {
				saved["receipt"] = summary
			}
			return saved
		})
		if err != nil && permitted {
			a.Store.recordRefusal(r.Context(), user, privateUpload(write, raw, ""), err)
		}
		return result, false, err
	}

	if id := privateCloudID(path); id != "" && (r.Method == http.MethodGet || r.Method == http.MethodDelete) {
		query := r.URL.Query()
		expected, err := privateCloudExpectedRevision(query.Get("expectedRevision"), r.Method == http.MethodDelete)
		if err != nil {
			return nil, false, err
		}
		if r.Method == http.MethodGet {
			metadata := query.Get("metadata")
			if metadata != "" && metadata != "1" {
				return nil, false, bad("Invalid private cloud metadata request")
			}
			result, err := a.Store.read(r.Context(), func(q *Queries) any {
				if metadata == "1" {
					return a.Store.privateCloudMetadata(q, user, id, expected)
				}
				return a.Store.privateCloudItem(q, user, id, expected)
			})
			return result, false, err
		}
		result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
			return a.Store.deletePrivateCloudItem(q, user, id, expected)
		})
		return result, false, err
	}
	return nil, false, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
}

func privateCloudExpectedRevision(raw string, required bool) (int64, error) {
	if raw == "" && !required {
		return 0, nil
	}
	revision, err := strconv.ParseInt(raw, 10, 64)
	if err != nil || revision < 1 {
		return 0, bad("Invalid expected private cloud revision")
	}
	return revision, nil
}

func (a *API) cloudSessionPreferences(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	switch r.Method {
	case http.MethodGet:
		return a.Store.read(r.Context(), func(q *Queries) any {
			return Object{"includeToolCalls": accountIncludesSessionTools(q, user, false)}
		})
	case http.MethodPut, http.MethodPost:
		raw, err := readBytes(w, r, 1024)
		if err != nil {
			return nil, err
		}
		var settings struct {
			IncludeToolCalls *bool `json:"includeToolCalls"`
		}
		if !decodeStrictJSON(raw, &settings) || settings.IncludeToolCalls == nil {
			return nil, bad("Choose whether to include session tool calls")
		}
		return a.Store.transaction(r.Context(), func(q *Queries) any {
			q.Exec(`insert into orka.cloud_session_preferences(owner_id, include_tool_calls) values($1,$2)
				on conflict(owner_id) do update set include_tool_calls=excluded.include_tool_calls`, user, *settings.IncludeToolCalls)
			return Object{"includeToolCalls": *settings.IncludeToolCalls}
		})
	}
	return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
}

func privateCloudMCPRead(q *Queries, user string) bool {
	row := q.One("select private_mcp_read from orka.cloud_session_preferences where owner_id=$1", user)
	return row == nil || flag(row["private_mcp_read"])
}

// privateCloudSettings reads and changes the account's Only me settings
// (privateCloudSettings and privateCloudSettingsUpdate in the protocol). An
// update changes only the fields it sends.
func (a *API) privateCloudSettings(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	switch r.Method {
	case http.MethodGet:
		return a.Store.read(r.Context(), func(q *Queries) any { return privateCloudSettingsOf(q, user) })
	case http.MethodPut, http.MethodPost:
		raw, err := readBytes(w, r, 1024)
		if err != nil {
			return nil, err
		}
		value, err := decode(raw)
		if err == nil {
			value, err = ValidateContract("privateCloudSettingsUpdate", value)
		}
		if err != nil {
			return nil, bad("Invalid Only me settings")
		}
		input := object(value)
		grant := cliGrantFrom(r.Context())
		// thencee must not lift a pause on its own use of Only me items.
		if _, ok := input["allowMcpRead"]; ok && grant != nil {
			return nil, cliNotGranted("thencee can't change whether assistants and thencee use Only me items.")
		}
		var kinds []string
		var stored any
		if listed, ok := input["captureKinds"]; ok {
			kinds = orderedCaptureKinds(stringsOf(listed))
			stored = kinds
		}
		return a.Store.transaction(r.Context(), func(q *Queries) any {
			q.Exec(`insert into orka.cloud_session_preferences(owner_id) values($1) on conflict (owner_id) do nothing`, user)
			// The lock holds the kinds and the pause as read here until the update.
			row := q.One(`select capture_kinds, private_mcp_read from orka.cloud_session_preferences where owner_id=$1 for update`, user)
			current := stringsOf(row["capture_kinds"])
			// Without Only me items, thencee may only narrow capture. Recording
			// the notice, turning capture on and adding a kind need them. The
			// sign-in's items were worked out before this lock, so a pause that
			// has committed since removes them too.
			widens := input["noticeSeen"] == true || input["captureItems"] == true ||
				slices.ContainsFunc(kinds, func(kind string) bool { return !includes(current, kind) })
			if widens && grant != nil && !(grant.personal && flag(row["private_mcp_read"])) {
				q.Check(cliWithoutPersonal())
				return nil
			}
			// The notice keeps the first time it was seen.
			q.Exec(`update orka.cloud_session_preferences set private_mcp_read=coalesce($2, private_mcp_read),
				capture_items=coalesce($3, capture_items), capture_kinds=coalesce($4, capture_kinds),
				capture_notice_at=case when $5 then coalesce(capture_notice_at, now()) else capture_notice_at end
				where owner_id=$1`, user, input["allowMcpRead"], input["captureItems"], stored, input["noticeSeen"] == true)
			return privateCloudSettingsOf(q, user)
		})
	default:
		return nil, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
	}
}

// privateCloudSettingsOf reads the account's Only me settings. An account
// without a row gets the defaults its row would have.
func privateCloudSettingsOf(q *Queries, user string) Object {
	row := q.One(`select private_mcp_read, capture_items, capture_kinds, capture_notice_at
		from orka.cloud_session_preferences where owner_id=$1`, user)
	if row == nil {
		return Object{"allowMcpRead": true, "captureItems": true, "captureKinds": slices.Clone(captureKinds), "captureNoticeAt": nil}
	}
	return Object{"allowMcpRead": flag(row["private_mcp_read"]), "captureItems": flag(row["capture_items"]),
		"captureKinds": stringsOf(row["capture_kinds"]), "captureNoticeAt": row["capture_notice_at"]}
}

// orderedCaptureKinds lists the capture kinds in kinds once each, in protocol
// order. Updates store them so.
func orderedCaptureKinds(kinds []string) []string {
	ordered := []string{}
	for _, kind := range captureKinds {
		if includes(kinds, kind) {
			ordered = append(ordered, kind)
		}
	}
	return ordered
}

func accountIncludesSessionTools(q *Queries, user string, lock bool) bool {
	query := "select include_tool_calls from orka.cloud_session_preferences where owner_id=$1"
	if lock {
		query += " for share"
	}
	return flag(q.One(query, user)["include_tool_calls"])
}

func (s *Store) privateCloudList(q *Queries, user string, query privateCloudQuery) Object {
	if query.Limit == 0 {
		query.Limit = 50
	}
	scope, project := "", any(nil)
	switch {
	case query.Project == privateCloudNoProject:
		scope = privateCloudNoProject
	case query.Project != "":
		scope, project = "project", query.Project
	}
	if !q.Require((query.Kind == "" || privateCloudKind(query.Kind)) && query.Limit > 0 && query.Limit <= 100 &&
		(scope != "project" || validUUID(query.Project)), 400, "Invalid private cloud filters") {
		return nil
	}
	var at *time.Time
	var id *string
	if query.Cursor != "" {
		decoded, err := base64.RawURLEncoding.DecodeString(query.Cursor)
		stamp, key, found := strings.Cut(string(decoded), " ")
		parsed, timeErr := time.Parse(time.RFC3339Nano, stamp)
		if !q.Require(len(query.Cursor) <= 128 && err == nil && found && timeErr == nil && validUUID(key),
			400, "Invalid private cloud cursor") {
			return nil
		}
		at, id = &parsed, &key
	}
	rows := q.Rows(`select `+privateCloudColumns+`,
		to_char(updated_at at time zone 'UTC', 'YYYY-MM-DD"T"HH24:MI:SS.US"Z"') as "cursorAt"
		from orka.private_cloud_items item where owner_id=$1 and content is not null
		and ($2='' or kind=$2) and ($3::timestamptz is null or (updated_at,id)<($3,$4::uuid))
		and kind=any($6::text[])
		and ($7='' or ($7='project' and project_id=$8::uuid and not `+privateCloudUnfiled+`) or ($7='none' and `+privateCloudUnfiled+`))
		order by updated_at desc,id desc limit $5`, user, query.Kind, at, id, query.Limit+1, query.Kinds, scope, project)
	var next any
	if len(rows) > query.Limit {
		rows = rows[:query.Limit]
		last := rows[len(rows)-1]
		next = base64.RawURLEncoding.EncodeToString([]byte(text(last["cursorAt"]) + " " + text(last["id"])))
	}
	for _, row := range rows {
		delete(row, "cursorAt")
	}
	return Object{"items": rows, "nextCursor": next}
}

func (s *Store) privateCloudMetadata(q *Queries, user, id string, expectedRevision int64) Object {
	return s.readPrivateCloudItem(q, user, id, expectedRevision, true)
}

func (s *Store) privateCloudItem(q *Queries, user, id string, expectedRevision int64) Object {
	return s.readPrivateCloudItem(q, user, id, expectedRevision, false)
}

func (s *Store) readPrivateCloudItem(q *Queries, user, id string, expectedRevision int64, metadataOnly bool) Object {
	if !q.Require(validUUID(id) && expectedRevision >= 0, 400, "Invalid private cloud item selection") {
		return nil
	}
	columns := privateCloudColumns
	if !metadataOnly {
		// The name is shown only while the owner can still open the project.
		columns += `, encoding, content, content_bytes, content_hash,
			(select filed.name from (` + privateCloudOpenProject + `) filed) as "projectName"`
	}
	row := q.One("select "+columns+" from orka.private_cloud_items item where owner_id=$1 and id=$2", user, id)
	cli := q.cliCaller(user)
	if !q.Require(row != nil && (metadataOnly || row["title"] != nil) && (cli == nil || cli.reads(text(row["kind"]))), 404, "Private cloud item unavailable") ||
		!q.Require(expectedRevision == 0 || number(row["revision"]) == expectedRevision, 409, "Private cloud item changed") {
		return nil
	}
	if metadataOnly {
		if row["title"] == nil {
			delete(row, "title")
			row["deleted"] = true
		}
		return row
	}
	if cli != nil && !cli.includesProject(text(row["projectId"])) {
		// A sign-in doesn't learn the name of a project outside its grant.
		row["projectName"] = nil
	}
	compressed, _ := row["content"].([]byte)
	content, err := decodePrivateCloudContent(text(row["encoding"]), compressed, number(row["content_bytes"]), text(row["content_hash"]))
	if !q.Check(err) {
		return nil
	}
	for _, key := range []string{"encoding", "content_hash", "content_bytes"} {
		delete(row, key)
	}
	row["content"] = content
	return row
}

// privateItemChanged refuses an Only me save based on a revision that another
// of the author's machines has replaced.
const privateItemChanged = "private_item_changed"

// Hold the settings through the write so a concurrent opt-out or kind change
// takes effect in transaction order. No settings row means no confirmed notice.
func requireAutomaticCapture(q *Queries, user, kind string) bool {
	if kind == "instructions" {
		kind = "memory"
	}
	row := q.One(`select capture_items, capture_kinds, capture_notice_at, private_mcp_read
		from orka.cloud_session_preferences where owner_id=$1 for share`, user)
	if q.cliCaller(user) != nil && row != nil && !flag(row["private_mcp_read"]) {
		return q.Check(cliWithoutPersonal())
	}
	return q.RequireCode(row != nil && row["capture_notice_at"] != nil && flag(row["capture_items"]) &&
		includes(stringsOf(row["capture_kinds"]), kind), 403, "automatic_capture_disabled", "Automatic Only me capture is disabled for this item")
}

// savePrivateCloudItem saves an Only me item and reports the save's outcome:
// kept, or dropped when the item already held the same title and content.
func (s *Store) savePrivateCloudItem(q *Queries, user string, write privateCloudWrite, plain, compressed []byte, requiresPreference, metadataOnly bool, fixedProject *string) (Object, intakeOutcome) {
	if !q.cliChangesItem(user, write.ID, write.ExpectedRevision > 0) || !s.privateSavingAllowed(q, user, write, fixedProject != nil) || !q.cliSavesPrivate(user, write.Kind) {
		return nil, intakeOutcome{}
	}
	if requiresPreference && !q.RequireCode(accountIncludesSessionTools(q, user, true), 409, "session_tools_disabled",
		"Enable session tool details or save the readable transcript without them") {
		return nil, intakeOutcome{}
	}
	hash := bytesHash(plain)
	args := []any{user, write.ID, write.Kind, write.Title, privateCloudEncoding, compressed, len(plain), hash}
	var saved Object
	if write.ExpectedRevision == 0 {
		saved = q.One(`insert into orka.private_cloud_items(owner_id,id,kind,title,encoding,content,content_bytes,content_hash,revision,project_id)
			values($1,$2,$3,$4,$5,$6,$7,$8,1,$9) on conflict (owner_id,id) do nothing returning `+privateCloudColumns, append(args, write.ProjectID)...)
	} else {
		saved = q.One(`update orka.private_cloud_items set title=$4, encoding=$5, content=$6, content_bytes=$7, content_hash=$8,
			revision=revision+1, updated_at=clock_timestamp() where owner_id=$1 and id=$2 and kind=$3 and revision=$9
			and ($10::uuid is null or project_id=$10)
			and (title is distinct from $4 or content_hash is distinct from $8) returning `+privateCloudColumns,
			append(args, write.ExpectedRevision, fixedProject)...)
	}
	outcome := intakeOutcome{status: intakeKept, revision: number(saved["revision"])}
	if saved == nil {
		// A repeated request can succeed without changing the revision. A superseded
		// body or a retry against a deleted copy cannot create a new revision.
		current := q.One("select "+privateCloudColumns+", content_hash from orka.private_cloud_items where owner_id=$1 and id=$2 for update", user, write.ID)
		revision := number(current["revision"])
		projectMatches := fixedProject == nil || strings.EqualFold(text(current["projectId"]), *fixedProject)
		if !q.RequireCode(current != nil && current["kind"] == write.Kind && current["title"] == write.Title &&
			current["content_hash"] == hash && projectMatches && (write.ExpectedRevision == revision || write.ExpectedRevision == revision-1),
			409, privateItemChanged, "Private cloud item changed") {
			return nil, intakeOutcome{}
		}
		delete(current, "content_hash")
		saved, outcome = current, intakeOutcome{status: intakeDropped, reason: reasonUnchanged}
	}
	// Filing an item under its project is not a new revision of its content.
	if write.ProjectID != nil && !strings.EqualFold(text(saved["projectId"]), *write.ProjectID) {
		saved["projectId"] = q.One(`update orka.private_cloud_items set project_id=$3 where owner_id=$1 and id=$2
			returning project_id`, user, write.ID, *write.ProjectID)["project_id"]
		outcome = intakeOutcome{status: intakeKept, revision: number(saved["revision"])}
	}
	if metadataOnly {
		return saved, outcome
	}
	content, err := decode(plain)
	if !q.Check(err) {
		return nil, intakeOutcome{}
	}
	saved["content"] = content
	return saved, outcome
}

// privateCloudOpenProject selects the project an item is filed under while its
// owner can still open it: they are a member, and it is neither archived nor
// deleted. The team's half of the Library uses the same rule.
const privateCloudOpenProject = `select p.id,p.name from orka.projects p
	join orka.members m on m.project_id=p.id and m.user_id=item.owner_id
	where p.id=item.project_id and p.archived_at is null and p.deleted_at is null`

// privateCloudUnfiled matches an item that belongs to no project its owner can
// open. It covers items saved before projects were recorded, and the items an
// author keeps after leaving a project.
const privateCloudUnfiled = `not exists(` + privateCloudOpenProject + `)`

// privateSavingAllowed refuses a save into a project the caller cannot open, or
// one whose Owner turned Only me saving off. A request that names no project is
// held to the project the item is already filed under, while its author is a member.
func (s *Store) privateSavingAllowed(q *Queries, user string, write privateCloudWrite, lockProject bool) bool {
	named := write.ProjectID != nil
	project := ""
	if named {
		project = *write.ProjectID
	} else if write.ExpectedRevision > 0 {
		project = text(q.One("select project_id from orka.private_cloud_items where owner_id=$1 and id=$2", user, write.ID)["project_id"])
	}
	if project == "" {
		return q.Err() == nil
	}
	query := `select p.archived_at,p.deleted_at from orka.projects p
		join orka.members m on m.project_id=p.id where p.id=$1 and m.user_id=$2`
	if lockProject {
		// Check current access and project state after any in-progress removal,
		// archive or membership change. Keep both rows stable through the save.
		query += " for share of p,m"
	}
	row := q.One(query, project, user)
	denial := denialOf(row)
	if named {
		denial = q.grantDenial(user, project, denial)
	}
	if denial != "" {
		if named {
			denial.refuse(q)
		}
		return q.Err() == nil
	}
	return requirePrivateSaving(q, project)
}

// cliChangesItem lets a thencee sign-in change only an item it can read. An
// item that is missing where an update or delete needs one, or of a kind
// outside the grant, answers 404 as a read does, before anything about its
// project. An item filed in a project outside the grant gets not_granted while
// the author can still open that project: an update, with or without a
// project, and a delete. The sign-in never learns that project's Only me
// saving setting either. An item whose project the author can no longer open
// is in their personal space.
func (q *Queries) cliChangesItem(user, id string, existing bool) bool {
	cli := q.cliCaller(user)
	if cli == nil {
		return true
	}
	item := q.One("select kind,project_id from orka.private_cloud_items where owner_id=$1 and id=$2", user, id)
	if item == nil && !existing {
		return q.Err() == nil
	}
	if !q.Require(item != nil && cli.reads(text(item["kind"])), 404, "Private cloud item unavailable") {
		return false
	}
	project := text(item["project_id"])
	if project == "" {
		return true
	}
	row := q.One(`select p.archived_at,p.deleted_at from orka.projects p
		join orka.members m on m.project_id=p.id where p.id=$1 and m.user_id=$2`, project, user)
	if q.grantDenial(user, project, denialOf(row)) == deniedNotGranted {
		deniedNotGranted.refuse(q)
	}
	return q.Err() == nil
}

// requirePrivateSaving refuses when the Owner turned Only me saving off. A team
// write locks the project and then retires the author's item, so this locks the
// project before the item too, and the two cannot wait on each other. Callers
// check membership first, so only a member can hold that lock.
func requirePrivateSaving(q *Queries, project string) bool {
	row := q.One("select private_saving from orka.projects where id=$1 for share", project)
	return q.RequireCode(flag(row["private_saving"]), 403, "private_saving_disabled",
		"The project owner turned off Only me saving for this project")
}

// assignPrivateCloudProject files items saved before projects were recorded.
// It changes neither their revision nor their place in the list, and it leaves
// an item that already names a project alone. A project whose Owner turned Only
// me saving off takes no items.
func (s *Store) assignPrivateCloudProject(q *Queries, user, project string, ids []string) Object {
	s.member(q, user, project)
	if q.Err() != nil || !requirePrivateSaving(q, project) {
		return nil
	}
	// A thencee CLI files only the kinds it may save.
	updated := q.Exec(`update orka.private_cloud_items set project_id=$2
		where owner_id=$1 and id=any($3::uuid[]) and project_id is null and content is not null
		and kind=any($4::text[])`, user, project, ids, q.cliCaller(user).privateKinds(true))
	return Object{"projectId": strings.ToLower(project), "updated": updated}
}

// tombstonePrivateCloudItem clears an item and keeps its revision line, so a
// stale copy on another device cannot quietly bring it back. An expected
// revision of zero accepts whichever revision is current.
func tombstonePrivateCloudItem(q *Queries, user, id string, expectedRevision int64) Object {
	return q.One(`update orka.private_cloud_items set title=null, encoding=null, content=null,
		content_bytes=null, content_hash=null, revision=revision+1, updated_at=clock_timestamp()
		where owner_id=$1 and id=$2 and ($3::bigint=0 or revision=$3::bigint) and content is not null returning revision`, user, id, expectedRevision)
}

// retirePublishedPrivateItem removes the author's Only me item once the team
// holds the same item, so publishing leaves one item and not two. It keeps an
// item filed under another project, and one whose content differs from what
// was published, such as edits made while a suggestion awaited review. A
// session goes only when the team's transcript holds everything the private
// one saved. An approved session suggestion keeps it.
func (s *Store) retirePublishedPrivateItem(q *Queries, author, project string, resource Object, reviewed bool) {
	id := text(resource["resourceId"])
	row := q.One(`select kind,revision,encoding,content,content_bytes,content_hash from orka.private_cloud_items
		where owner_id=$1 and id=$2 and content is not null and (project_id is null or project_id=$3) for update`,
		author, id, project)
	if row == nil {
		return
	}
	kind := text(row["kind"])
	if kind == "session" && (reviewed || text(resource["kind"]) != "session") {
		return
	}
	compressed, _ := row["content"].([]byte)
	plain, err := privateCloudPlain(text(row["encoding"]), compressed, number(row["content_bytes"]), text(row["content_hash"]))
	if err != nil {
		return
	}
	var same bool
	if kind == "session" {
		same = s.teamTranscriptHolds(project, resource, plain)
	} else {
		same = samePrivateContent(kind, plain, resource)
	}
	if same {
		tombstonePrivateCloudItem(q, author, id, number(row["revision"]))
	}
}

// teamTranscriptHolds reports whether the team's session holds everything a
// private transcript saved, so removing the private copy loses nothing: the
// same provider, each saved turn in order with its text and any tool calls it
// kept, and each saved file path. The team copy may continue the conversation,
// add tool calls to turns that saved none, and add files. A team session it
// can't read holds nothing.
func (s *Store) teamTranscriptHolds(project string, resource Object, private []byte) bool {
	var saved cloudTranscript
	team, _, err := s.decodeTeamSessionTranscript(project, resource)
	if err != nil || team == nil || !decodeStrictJSON(private, &saved) || saved.Provider != team.Provider {
		return false
	}
	next := 0
	for _, turn := range saved.Turns {
		for {
			if next == len(team.Turns) {
				return false
			}
			held := team.Turns[next]
			next++
			if turn.Role == held.Role && turn.Text == held.Text && (len(turn.Tools) == 0 || slices.Equal(turn.Tools, held.Tools)) {
				break
			}
			// A copy with tool calls gives a call that follows a user turn a
			// turn of its own, with no text. A copy without them has no such turn.
			if trim(held.Text) != "" || len(held.Tools) == 0 {
				return false
			}
		}
	}
	for _, path := range saved.Files {
		if !slices.Contains(team.Files, path) {
			return false
		}
	}
	return true
}

func (s *Store) deletePrivateCloudItem(q *Queries, user, id string, expectedRevision int64) Object {
	// The route needs write access, so a sign-in deletes each kind it can read.
	if !q.cliChangesItem(user, id, true) {
		return nil
	}
	revision := tombstonePrivateCloudItem(q, user, id, expectedRevision)
	if revision == nil {
		existing := q.One("select revision, title from orka.private_cloud_items where owner_id=$1 and id=$2", user, id)
		if !q.Require(existing != nil, 404, "Private cloud item unavailable") ||
			!q.Require(existing["title"] == nil && number(existing["revision"])-1 == expectedRevision, 409, "Private cloud item changed") {
			return nil
		}
		revision = existing
	}
	return Object{"id": id, "revision": revision["revision"], "deleted": true}
}
