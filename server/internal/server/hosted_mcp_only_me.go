package server

import (
	"bytes"
	"compress/gzip"
	"context"
	"encoding/base64"
	"io"
	"strings"
	"time"
	"unicode/utf8"
)

// Hosted MCP read tools list a project's Team items and the caller's Only me
// items in one list. Every item carries its audience, and the audience
// argument chooses team, personal or all.

// onlyMeLabel marks an Only me block in project context.
const onlyMeLabel = "Only me: visible only to you. Don't quote it into Team items."

// onlyMeSortProject is an Only me item's project in a catalog's order, so its
// place depends on its own updatedAt and ID alone.
const onlyMeSortProject = "00000000-0000-0000-0000-000000000000"

// onlyMeVisible matches the caller's ($1) saved Only me items, unless they
// paused access to them for assistants and the thencee CLI.
const onlyMeVisible = `item.owner_id=$1 and item.content is not null and not exists(select 1 from orka.cloud_session_preferences paused
	where paused.owner_id=item.owner_id and not paused.private_mcp_read)`

// onlyMeFiled joins the project an item is filed under while its author can
// still open it.
const onlyMeFiled = ` left join lateral (` + privateCloudOpenProject + `) filed on true`

// onlyMeScope narrows the items as the Library does: every item for ”, a
// project's items for its ID, and for none the items in no project their
// author can open. It needs onlyMeFiled.
func onlyMeScope(param string) string {
	return `(` + param + `='' or (` + param + `='` + privateCloudNoProject + `' and filed.id is null) or filed.id::text=` + param + `)`
}

// onlyMeList chooses the Only me items that a hosted list returns beside the
// team's items, or instead of them.
type onlyMeList struct {
	team  bool     // the team's items are listed too
	kinds []string // the Only me kinds to list
	scope string   // '', a project ID, or none
	// Where a list in revision order resumes its Only me items.
	after *onlyMePosition
}

// hostedMCPAudience reads and removes a read tool's audience. Without one, a
// connection that includes Only me items reads both audiences. all narrows to
// team without them, and personal needs them.
func hostedMCPAudience(grant hostedMCPGrant, input Object) (string, error) {
	raw, given := input["audience"]
	delete(input, "audience")
	audience, _ := raw.(string)
	switch {
	case !given && grant.personal:
		return audienceAll, nil
	case !given:
		return audienceTeam, nil
	case !includes([]string{audienceTeam, audiencePersonal, audienceAll}, audience):
		return "", bad("Choose the team, personal or all audience")
	case audience == audiencePersonal && !grant.personal:
		return "", hostedMCPOnlyMeUnavailable()
	case !grant.personal:
		return audienceTeam, nil
	}
	return audience, nil
}

func hostedMCPOnlyMeUnavailable() error {
	return &HTTPError{Status: 404, Message: "Only me items are unavailable for this connection"}
}

func hostedMCPProjectUnavailable() error {
	return &HTTPError{Status: 404, Message: "Project unavailable for this connection"}
}

// hostedMCPListScope checks a list's project. Team items need a project the
// connection can read, and so does a projectId with any audience. A list
// without a project, or with none, holds Only me items.
func hostedMCPListScope(grant hostedMCPGrant, input Object, audience string, projectRequired bool) (string, *onlyMeList, error) {
	raw, named := input["projectId"]
	project := strings.ToLower(text(raw))
	switch {
	case named && raw != text(raw):
		return "", nil, hostedMCPProjectUnavailable()
	case validUUID(project):
		if !includes(grant.projects, project) {
			return "", nil, hostedMCPProjectUnavailable()
		}
	case projectRequired || audience == audienceTeam || project != "" && project != privateCloudNoProject:
		return "", nil, hostedMCPProjectUnavailable()
	default:
		audience = audiencePersonal
	}
	if audience == audienceTeam {
		return project, nil, nil
	}
	return project, &onlyMeList{team: audience == audienceAll, scope: project}, nil
}

// hostedMCPArguments checks a read tool's other arguments against the shared
// schema, which names a project by its ID. A personal list may name none, or
// no project.
func hostedMCPArguments(name, project string, input Object) (Object, error) {
	check := clone(input)
	check["projectId"] = project
	if !validUUID(project) {
		check["projectId"] = onlyMeSortProject
	}
	parsed, err := ValidateContract("mcp:"+name, check)
	if err != nil {
		return nil, bad("Invalid tool arguments. Check the tool schema.")
	}
	result := object(parsed)
	result["projectId"] = project
	return result, nil
}

// onlyMeItem reads one of the caller's saved Only me items and its content.
// The content is nil when the saved bytes don't verify, so one damaged item
// doesn't fail a list.
func onlyMeItem(q *Queries, user, id string) (Object, Object) {
	row := q.One(`select `+privateCloudColumns+`, encoding, content, content_bytes, content_hash
		from orka.private_cloud_items where owner_id=$1 and id=$2 and content is not null`, user, id)
	if row == nil {
		return nil, nil
	}
	compressed, _ := row["content"].([]byte)
	content, err := decodePrivateCloudContent(text(row["encoding"]), compressed, number(row["content_bytes"]), text(row["content_hash"]))
	for _, key := range []string{"encoding", "content", "content_bytes", "content_hash"} {
		delete(row, key)
	}
	if err != nil {
		return row, nil
	}
	return row, content
}

// onlyMeSource describes an Only me item in a list. It has no repository, and
// its author is the caller.
func onlyMeSource(user string, row Object) Object {
	return Object{"id": row["id"], "projectId": row["projectId"], "sourceId": nil, "title": row["title"], "kind": row["kind"],
		"provider": nil, "ownerId": user, "updatedBy": user, "updatedAt": row["updatedAt"], "revision": row["revision"],
		"audience": audiencePersonal}
}

// onlyMeText is what an assistant reads of an Only me item: its text, a
// skill's SKILL.md, or a session's readable conversation without its tool
// records.
func onlyMeText(kind string, content Object) string {
	switch kind {
	case "skill":
		for _, file := range array(content["files"]) {
			if field(file, "path") == "SKILL.md" {
				data, err := hostedMCPPrivateFileBytes(file)
				if err == nil && utf8.Valid(data) {
					return strings.TrimPrefix(string(data), "\ufeff")
				}
			}
		}
		return ""
	case "session":
		var transcript strings.Builder
		for _, turn := range array(content["turns"]) {
			message, role := text(field(turn, "text")), text(field(turn, "role"))
			if strings.TrimSpace(message) == "" || !includes([]string{"user", "assistant"}, role) {
				continue
			}
			transcript.WriteString("## " + role + "\n\n" + message + "\n\n")
		}
		if files := stringsOf(content["files"]); len(files) > 0 {
			transcript.WriteString("## Files touched\n\n- " + strings.Join(files, "\n- ") + "\n\n")
		}
		return transcript.String()
	}
	return text(content["text"])
}

// onlyMeSkillFiles is an Only me skill's manifest, with each file's digest of
// the bytes get_skill_file serves.
func onlyMeSkillFiles(content Object) ([]Object, error) {
	files := []Object{}
	for _, file := range array(content["files"]) {
		data, err := hostedMCPPrivateFileBytes(file)
		if err != nil {
			return nil, err
		}
		files = append(files, Object{"path": field(file, "path"), "hash": bytesHash(data), "size": len(data), "executable": flag(field(file, "executable"))})
	}
	return files, nil
}

// onlyMeSkillFrontmatter reads an Only me skill's frontmatter from its
// SKILL.md, through the cache that team skills share.
func onlyMeSkillFrontmatter(content Object) skillFrontmatter {
	for _, file := range array(content["files"]) {
		if field(file, "path") != "SKILL.md" {
			continue
		}
		data, err := hostedMCPPrivateFileBytes(file)
		if err != nil {
			return skillFrontmatter{}
		}
		return cachedSkillFrontmatter(bytesHash(data), func() ([]byte, bool) { return data, true })
	}
	return skillFrontmatter{}
}

// onlyMeSessionProvider reads a saved session's provider from the start of
// its compressed transcript, which the API writes with the format and the
// provider first. It returns "" when they aren't there.
func onlyMeSessionProvider(head []byte) string {
	reader, err := gzip.NewReader(bytes.NewReader(head))
	if err != nil {
		return ""
	}
	defer reader.Close()
	start := make([]byte, 96)
	n, _ := io.ReadFull(reader, start)
	rest, ok := strings.CutPrefix(string(start[:n]), `{"format":"`+cloudTranscriptFormat+`","provider":"`)
	provider, _, closed := strings.Cut(rest, `"`)
	if !ok || !closed || !includes(cloudTranscriptProviders, provider) {
		return ""
	}
	return provider
}

// onlyMePosition is the last Only me item a page took, in the order of the
// item list: newest first, then by ID.
type onlyMePosition struct {
	At string `json:"at"`
	ID string `json:"id"`
}

// onlyMePositionLayout is how a position records an Only me item's
// updatedAt: in UTC with microseconds, as onlyMeRows reads it.
const onlyMePositionLayout = "2006-01-02T15:04:05.000000Z"

// cursorYear says whether a cursor's time is one the API can have written,
// in years 1 to 9999 UTC.
func cursorYear(at time.Time) bool {
	year := at.UTC().Year()
	return year >= 1 && year <= 9999
}

// validPositionTime says whether at is a time in the form a position records
// it, so a crafted time never reaches the database.
func validPositionTime(at string) bool {
	parsed, err := time.Parse(onlyMePositionLayout, at)
	return err == nil && cursorYear(parsed)
}

// unionCursor resumes a list in revision order that holds Only me items: the
// team reader's own cursor, and the last Only me item's position. Either is
// absent when the page took nothing from that source yet.
type unionCursor struct {
	Team     any             `json:"team,omitempty"`
	Personal *onlyMePosition `json:"personal,omitempty"`
}

func (c unionCursor) encode() string {
	return base64.RawURLEncoding.EncodeToString(jsonBytes(c))
}

func parseUnionCursor(token string) (unionCursor, error) {
	invalid := bad("Invalid page cursor")
	raw, err := base64.RawURLEncoding.DecodeString(token)
	if len(token) > 1024 || err != nil {
		return unionCursor{}, invalid
	}
	decoded, err := decode(raw)
	cursor := object(decoded)
	if err != nil || cursor == nil {
		return unionCursor{}, invalid
	}
	result := unionCursor{Team: cursor["team"]}
	for key := range cursor {
		if key != "team" && key != "personal" {
			return unionCursor{}, invalid
		}
	}
	if raw, ok := cursor["personal"]; ok {
		position := object(raw)
		at, id := text(position["at"]), text(position["id"])
		if !validPositionTime(at) || !validUUID(id) || len(position) != 2 {
			return unionCursor{}, invalid
		}
		result.Personal = &onlyMePosition{At: at, ID: id}
	}
	return result, nil
}

// onlyMeRows lists the Only me items of a list in revision order, newest
// first after a position, a window of listWindow rows at a time. It reads no
// content but the start of a session, which names its provider.
func onlyMeRows(q *Queries, user string, only *onlyMeList) ([]Object, bool) {
	var at, id any
	if only.after != nil {
		at, id = only.after.At, only.after.ID
	}
	rows := q.Rows(`select item.id, item.kind, item.title, item.revision, item.project_id as "projectId", item.updated_at as "updatedAt",
		to_char(item.updated_at at time zone 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US"Z"') as at,
		case when item.kind='session' then substring(item.content from 1 for 4096) end as head
		from orka.private_cloud_items item`+onlyMeFiled+`
		where `+onlyMeVisible+` and item.kind=any($2::text[]) and `+onlyMeScope("$3")+`
		and ($4::timestamptz is null or (item.updated_at,item.id)<($4::timestamptz,$5::uuid))
		order by item.updated_at desc, item.id desc limit $6`, user, only.kinds, only.scope, at, id, listWindow+1)
	if len(rows) > listWindow {
		return rows[:listWindow], true
	}
	return rows, false
}

// oneList merges a page's Team rows, in the tool's own order, with the
// caller's Only me rows, newest first. Each source keeps its own position, so
// the next page resumes both, and an item that changes between pages moves
// alone.
type oneList struct {
	team         []Object // readable rows from Reader.visible
	teamNext     any      // the team cursor past the scanned window, or nil
	personal     []Object
	personalMore bool
	ti, pi       int
	// After the last row of each source the page took, and the last it listed.
	taken, kept unionCursor
	// The page filled up before it reached a row it would list.
	cut bool
}

func (r Reader) oneList(q *Queries, project string, kinds []string, cursor any, ranked bool, only *onlyMeList) *oneList {
	list := &oneList{taken: unionCursor{Team: cursor}}
	if only == nil || only.team {
		list.team, list.teamNext = r.visible(q, project, kinds, cursor, ranked)
	}
	if only != nil {
		list.taken.Personal = only.after
		if len(only.kinds) > 0 {
			list.personal, list.personalMore = onlyMeRows(q, r.User, only)
		}
	}
	list.kept = list.taken
	return list
}

// next takes the next row and says whether it is an Only me row. It returns
// nil at the end, and where a source's window ends before the source does,
// because the rows that follow aren't known yet.
func (l *oneList) next() (Object, bool) {
	teamLeft, personalLeft := l.ti < len(l.team), l.pi < len(l.personal)
	if !teamLeft && (l.teamNext != nil || !personalLeft) || !personalLeft && l.personalMore {
		return nil, false
	}
	if teamLeft && (!personalLeft || teamBefore(l.team[l.ti], l.personal[l.pi])) {
		row := l.team[l.ti]
		l.ti++
		l.taken.Team = visibleCursor(row)
		return row, false
	}
	row := l.personal[l.pi]
	l.pi++
	l.taken.Personal = &onlyMePosition{At: text(row["at"]), ID: text(row["id"])}
	return row, true
}

// teamBefore puts a Team row first unless the Only me row is newer. Captured
// context follows every Only me item, as it follows the team's own context.
func teamBefore(team, personal Object) bool {
	if number(team["tier"]) != ordinaryContext {
		return false
	}
	updated, err := time.Parse(time.RFC3339Nano, text(field(team["payload"], "updatedAt")))
	at, _ := time.Parse(time.RFC3339Nano, text(personal["at"]))
	return err != nil || !at.After(updated)
}

// keep records a row the page lists.
func (l *oneList) keep(row Object, personal bool) {
	if personal {
		l.kept.Personal = &onlyMePosition{At: text(row["at"]), ID: text(row["id"])}
	} else {
		l.kept.Team = visibleCursor(row)
	}
}

// cursor is where the next page starts: after the last rows listed when the
// page filled up, otherwise after every row taken, or nil at the end. A team
// list keeps the team reader's cursor.
func (l *oneList) cursor(only *onlyMeList) any {
	next := l.kept
	if !l.cut {
		if l.ti == len(l.team) && l.teamNext == nil && l.pi == len(l.personal) && !l.personalMore {
			return nil
		}
		next = l.taken
		if l.ti == len(l.team) && l.teamNext != nil {
			next.Team = l.teamNext
		}
	}
	if only == nil {
		return next.Team
	}
	return next.encode()
}

// hostedMCPListCursor takes a list's string cursor apart: the team reader's
// part stays in input for the shared schema to check. A team cursor starts
// the Only me items from the newest.
func hostedMCPListCursor(input Object) (*onlyMePosition, error) {
	token, ok := input["cursor"].(string)
	if !ok {
		return nil, nil
	}
	cursor, err := parseUnionCursor(token)
	if err != nil {
		return nil, err
	}
	delete(input, "cursor")
	if cursor.Team != nil {
		input["cursor"] = cursor.Team
	}
	return cursor.Personal, nil
}

// hostedMCPOneList serves list_sessions and get_project_context, whose team
// items are in revision order.
func (a *API) hostedMCPOneList(ctx context.Context, grant hostedMCPGrant, origin, name string, input Object) (any, error) {
	audience, err := hostedMCPAudience(grant, input)
	if err != nil {
		return nil, err
	}
	after, err := hostedMCPListCursor(input)
	if err != nil {
		return nil, err
	}
	project, only, err := hostedMCPListScope(grant, input, audience, name == "get_project_context")
	if err != nil {
		return nil, err
	}
	if input, err = hostedMCPArguments(name, project, input); err != nil {
		return nil, err
	}
	reader := Reader{a.Store, grant.user, origin}
	if only != nil {
		only.after = after
		if name == "list_sessions" {
			only.kinds = []string{"session"}
		} else {
			only.kinds = []string{"memory", "instructions"}
		}
	}
	if name == "get_project_context" && !validMCPScope(text(input["scope"])) {
		return nil, bad("Choose a valid project-relative scope")
	}
	if !validUUID(project) {
		if text(input["sourceId"]) != "" {
			return nil, bad("Choose projectId when filtering sourceId")
		}
		return a.Store.read(ctx, func(q *Queries) any { return reader.sessionList(q, "", input, only) })
	}
	if source := text(input["sourceId"]); source != "" {
		if _, err := reader.scoped(ctx, project, func(q *Queries) any {
			a.Store.requireActiveSource(q, project, source)
			return nil
		}); err != nil {
			return nil, err
		}
	}
	return reader.scoped(ctx, project, func(q *Queries) any {
		if name == "list_sessions" {
			return reader.sessionList(q, project, input, only)
		}
		return reader.projectContext(q, project, input, only)
	})
}

// hostedMCPCatalog serves search_resources and list_skills, whose items are
// in one order by updatedAt across both audiences.
func (a *API) hostedMCPCatalog(ctx context.Context, grant hostedMCPGrant, origin, name string, input Object) (Object, error) {
	audience, err := hostedMCPAudience(grant, input)
	if err != nil {
		return nil, err
	}
	project, only, err := hostedMCPListScope(grant, input, audience, false)
	if err != nil {
		return nil, err
	}
	if input, err = hostedMCPArguments(name, project, input); err != nil {
		return nil, err
	}
	kinds := []string{"skill"}
	if name == "search_resources" {
		kinds = grant.kinds()
		if selected := stringsOf(input["kinds"]); len(selected) > 0 {
			kinds = nil
			for _, kind := range selected {
				if grant.allows(kind) {
					kinds = append(kinds, kind)
				}
			}
		}
		if len(kinds) == 0 {
			return Object{"items": []Object{}, "nextCursor": nil}, nil
		}
		input["kinds"] = kinds
	}
	if only != nil {
		only.kinds = kinds
	}
	if project == privateCloudNoProject {
		input["projectId"] = ""
	}
	reader := Reader{a.Store, grant.user, origin}
	result, err := a.Store.transaction(ctx, func(q *Queries) any { return reader.catalogPage(q, name, input, only) })
	return object(result), err
}

// onlyMeCatalogItem lists an Only me item in search_resources or list_skills,
// or returns nil when it doesn't match the query.
func (r Reader) onlyMeCatalogItem(q *Queries, name, query string, listed Object) Object {
	// A session whose title matches lists without its transcript, as a team
	// session does. The start of the transcript names its provider.
	if name == "search_resources" {
		session := q.One(`select `+privateCloudColumns+`, substring(content from 1 for 4096) as head
			from orka.private_cloud_items where owner_id=$1 and id=$2 and kind='session' and content is not null`, r.User, listed["resourceId"])
		if session != nil && matchesCatalogQuery(name, query, text(session["title"]), "") {
			head, _ := session["head"].([]byte)
			provider := onlyMeSessionProvider(head)
			return merge(onlyMeSource(r.User, session), Object{"category": "session", "provider": choose(provider == "", nil, provider),
				"excerpt": "", "truncated": false})
		}
	}
	row, content := onlyMeItem(q, r.User, text(listed["resourceId"]))
	if row == nil {
		return nil
	}
	kind := text(row["kind"])
	body := onlyMeText(kind, content)
	if !matchesCatalogQuery(name, query, text(row["title"]), "") && (content == nil || !matchesCatalogQuery(name, query, text(row["title"]), body)) {
		return nil
	}
	item := merge(onlyMeSource(r.User, row), Object{"category": kind})
	if kind == "session" && content != nil {
		item["provider"] = content["provider"]
	}
	if name == "list_skills" {
		files, err := onlyMeSkillFiles(content)
		if content == nil || err != nil {
			return nil
		}
		item["snapshotHash"] = skillSnapshotHash(values(files))
		item["logicalPath"] = nil
		describeSkill(item, files, onlyMeSkillFrontmatter(content), audiencePersonal, text(row["id"]))
		return item
	}
	item["excerpt"] = jsSlice(body, 0, 1000)
	item["truncated"] = jsLength(body) > 1000
	if content == nil {
		item["contentUnavailable"] = true
		item["note"] = "Content search is unavailable for this snapshot. Open it in Orka."
	}
	return item
}

// onlyMeContext lists an Only me memory or instructions in project context,
// labelled, or returns nil when a filter leaves it out. It belongs to no
// repository or folder.
func (r Reader) onlyMeContext(q *Queries, listed Object, source, query string) Object {
	if source != "" {
		return nil
	}
	row, content := onlyMeItem(q, r.User, text(listed["id"]))
	if row == nil || content == nil {
		return nil
	}
	body := onlyMeText(text(row["kind"]), content)
	if !matchesTerms(query, text(row["title"]), body) {
		return nil
	}
	return merge(onlyMeSource(r.User, row), Object{"scope": "", "excerpt": jsSlice(body, 0, 1800),
		"truncated": jsLength(body) > 1800, "label": onlyMeLabel})
}

// onlyMeSession lists an Only me session, or returns nil when a filter
// leaves it out. It belongs to no repository, and its author is the caller.
func (r Reader) onlyMeSession(row, input Object) Object {
	member := text(input["memberId"])
	if text(input["sourceId"]) != "" || member != "" && !strings.EqualFold(member, r.User) ||
		!matchesTerms(text(input["query"]), text(row["title"])) {
		return nil
	}
	if since := text(input["since"]); since != "" {
		start, err := time.Parse(time.RFC3339Nano, since)
		at, _ := time.Parse(time.RFC3339Nano, text(row["at"]))
		if err == nil && at.Before(start) {
			return nil
		}
	}
	head, _ := row["head"].([]byte)
	provider := onlyMeSessionProvider(head)
	if text(input["provider"]) != "" && provider != text(input["provider"]) {
		return nil
	}
	return merge(onlyMeSource(r.User, row), Object{"provider": choose(provider == "", nil, provider)})
}

// hostedMCPListPrivateItems runs the list_private_items alias through
// search_resources with audience personal. It keeps the alias's arguments,
// limits and string cursor, and returns at most 50 items a page.
func (a *API) hostedMCPListPrivateItems(ctx context.Context, grant hostedMCPGrant, origin string, input Object) (any, error) {
	kind := text(input["kind"])
	if raw, exists := input["kind"]; exists && (raw != kind || !grant.allows(kind)) {
		return nil, &HTTPError{Status: 404, Message: "This connection has no access to this data type"}
	}
	limit := int64(20)
	if raw := input["limit"]; raw != nil {
		limit = number(raw)
		if !hostedMCPUnsigned.MatchString(string(jsonBytes(raw))) || limit < 1 || limit > 100 {
			return nil, bad("Choose a list limit between 1 and 100")
		}
	}
	cursor, project := text(input["cursor"]), text(input["projectId"])
	if raw, exists := input["projectId"]; exists && raw != project || project != "" && project != privateCloudNoProject && !validUUID(project) {
		return nil, bad("Choose a project ID, or none for items in no project")
	}
	if len(cursor) > 1024 || len(input) > 4 {
		return nil, bad("Invalid private list arguments")
	}
	search := Object{"audience": audiencePersonal, "limit": min(limit, 50)}
	if kind != "" {
		search["kinds"] = []any{kind}
	}
	if project != "" {
		search["projectId"] = project
	}
	if cursor != "" {
		// The alias's cursor is the item's time and ID, which is where a
		// personal list in search_resources resumes too.
		decoded, err := base64.RawURLEncoding.DecodeString(cursor)
		stamp, id, found := strings.Cut(string(decoded), " ")
		at, timeErr := time.Parse(time.RFC3339Nano, stamp)
		if len(cursor) > 128 || err != nil || !found || timeErr != nil || !cursorYear(at) || !validUUID(id) {
			return nil, bad("Invalid private cloud cursor")
		}
		search["cursor"] = Object{"updatedAt": at.UTC().Format("2006-01-02T15:04:05.000000Z"), "projectId": onlyMeSortProject, "resourceId": strings.ToLower(id)}
	}
	result, err := a.hostedMCPCatalog(ctx, grant, origin, "search_resources", search)
	if err != nil {
		return nil, err
	}
	var next any
	if position := object(result["nextCursor"]); position != nil {
		next = base64.RawURLEncoding.EncodeToString([]byte(text(position["updatedAt"]) + " " + text(position["resourceId"])))
	}
	return Object{"items": result["items"], "nextCursor": next}, nil
}
