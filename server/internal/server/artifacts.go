package server

import (
	"context"
	"encoding/base64"
	"encoding/json"
	"net/http"
	"net/url"
	"strconv"
	"strings"
	"time"
	"unicode/utf8"

	"github.com/jackc/pgx/v5"
)

const (
	artifactsPath       = "/v2/artifacts"
	artifactDetailPath  = "/v2/artifacts/detail"
	artifactPublicPath  = "/v2/artifacts/public"
	artifactLinksPath   = "/v2/artifact-links"
	artifactPageSize    = 50
	artifactBatchSize   = 100
	artifactSessionSize = 4_000_000
)

func artifactUnavailable() *HTTPError {
	return &HTTPError{Status: http.StatusNotFound, Message: "Artifact unavailable"}
}

func artifactKind(kind string) bool {
	return kind == "skill" || kind == "session" || kind == "plan"
}

// The audience of a listed item. Only me items are "personal" on the wire,
// the value Hosted MCP already returns for them.
const (
	audienceTeam     = "team"
	audiencePersonal = "personal"
	audienceAll      = "all"
)

type artifactCursor struct {
	SortKey    string
	Title      string
	ProjectID  string
	ResourceID string
	// Empty in a cursor issued before the list could hold Only me items.
	Audience string `json:",omitempty"`
}

func parseArtifactCursor(token string) (artifactCursor, error) {
	var cursor artifactCursor
	if token == "" {
		return cursor, nil
	}
	if len(token) > 4096 {
		return cursor, bad("Invalid page cursor")
	}
	raw, err := base64.RawURLEncoding.DecodeString(token)
	if err != nil || json.Unmarshal(raw, &cursor) != nil ||
		!validUUID(cursor.ProjectID) || !validUUID(cursor.ResourceID) ||
		!includes([]string{"", audienceTeam, audiencePersonal}, cursor.Audience) ||
		strings.ContainsRune(cursor.SortKey, 0) || strings.ContainsRune(cursor.Title, 0) {
		return cursor, bad("Invalid page cursor")
	}
	if cursor.Audience == "" {
		cursor.Audience = audienceTeam
	}
	return cursor, nil
}

func (cursor artifactCursor) encode() string {
	return base64.RawURLEncoding.EncodeToString(jsonBytes(cursor))
}

type artifactCatalogFilter struct {
	kind, project, source, query, sort string
	// Without an audience the list holds team items only, as it always has.
	audience string
	// Only me items that belong to no project the caller can still open.
	unfiled bool
	cursor  artifactCursor
}

func (f artifactCatalogFilter) team() bool {
	return f.audience != audiencePersonal && !f.unfiled && artifactKind(f.kind)
}

// An Only me item records no repository, so a repository filter leaves it out.
func (f artifactCatalogFilter) personal() bool {
	return (f.audience == audiencePersonal || f.audience == audienceAll) && f.source == ""
}

func parseArtifactCatalogFilter(query url.Values) (artifactCatalogFilter, error) {
	f := artifactCatalogFilter{
		kind: query.Get("kind"), project: query.Get("projectId"), source: query.Get("sourceId"),
		query: strings.TrimSpace(query.Get("query")), sort: query.Get("sort"), audience: query.Get("audience"),
	}
	if f.sort == "" {
		f.sort = "name"
	}
	if f.audience == "" {
		f.audience = audienceTeam
	}
	private := f.audience == audiencePersonal || f.audience == audienceAll
	if private && f.project == privateCloudNoProject {
		f.project, f.unfiled = "", true
	}
	// Team memories and instructions are not artifacts. Only me ones are listed.
	if !(artifactKind(f.kind) || private && privateCloudKind(f.kind)) ||
		!includes([]string{audienceTeam, audiencePersonal, audienceAll}, f.audience) ||
		(f.project != "" && !validUUID(f.project)) ||
		(f.source != "" && !validUUID(f.source)) ||
		utf8.RuneCountInString(f.query) > 120 || strings.ContainsRune(f.query, 0) ||
		!includes([]string{"name", "repository", "recent"}, f.sort) {
		return f, bad("Invalid artifact filters")
	}
	cursor, err := parseArtifactCursor(query.Get("cursor"))
	f.cursor = cursor
	return f, err
}

// A read-only snapshot keeps catalog metadata and its permission decisions on
// the same versions without holding locks that block project sync.
func (s *Store) artifactCatalog(ctx context.Context, user string, f artifactCatalogFilter) (any, error) {
	return s.transactionWithOptions(ctx, pgx.TxOptions{IsoLevel: pgx.RepeatableRead, AccessMode: pgx.ReadOnly}, func(q *Queries) any {
		items := []Object{}
		var next any
		cursor := f.cursor
		var visibleCursor artifactCursor
		order, after := "asc", ">"
		if f.sort == "recent" {
			order, after = "desc", "<"
		}
		// Order and comparison are fixed choices above. All request data is bound.
		sql := artifactCatalogSQL(order, after)
		for q.err == nil {
			rows := q.Rows(sql, user, f.kind, f.project, f.source, f.query, f.sort,
				cursor.ProjectID, cursor.ResourceID, cursor.SortKey, cursor.Title, artifactBatchSize,
				f.team(), f.personal(), f.unfiled, cursor.Audience)
			for _, row := range rows {
				resource := object(row["payload"])
				cursor = artifactCursor{
					SortKey: text(row["sort_key"]), Title: text(row["sort_title"]),
					ProjectID: text(row["project_key"]), ResourceID: text(row["resource_key"]),
					Audience: text(row["audience"]),
				}
				// An Only me row is its owner's by construction. A team row
				// still passes the project's permissions.
				if cursor.Audience == audienceTeam && !s.artifactReadable(q, user, resource) {
					continue
				}
				if len(items) == artifactPageSize {
					// Generate cursors only from visible rows, including when a
					// long run of inaccessible items separates visible rows.
					next = visibleCursor.encode()
					return Object{"items": items, "nextCursor": next}
				}
				items = append(items, artifactSummary(resource, row))
				visibleCursor = cursor
			}
			if len(rows) < artifactBatchSize {
				break
			}
		}
		return Object{"items": items, "nextCursor": next}
	})
}

// The metadata joins are also used by the detail reader. A source can have a
// human-readable name before its GitHub repository is linked.
const artifactMetadataJoins = `
	join orka.projects p on p.id=r.project_id
	left join orka.project_sources source on source.project_id=r.project_id and source.id=(r.payload->>'sourceId')::uuid
	left join orka.project_sources merged_target on merged_target.project_id=source.project_id and merged_target.id=source.merged_into_source_id
	left join orka.source_repositories repo on repo.project_id=source.project_id and repo.source_id=coalesce(merged_target.id,source.id)
	left join orka.env_profiles profile on profile.user_id=(r.payload->>'owner')::uuid`

const artifactRepository = "coalesce(nullif(repo.repository->>'fullName',''),merged_target.name,source.name)"
const artifactMetadataColumns = "p.name as project_name," + artifactRepository + " as repository,profile.label as shared_by"

// An item with no project the caller can open sorts under this key, so a page
// cursor always carries a project ID.
const artifactNoProject = "'00000000-0000-0000-0000-000000000000'::uuid"

// The team's items and the caller's Only me items page as one list. Both
// halves produce the same columns and sort keys. The audience breaks the tie
// when an author keeps a private copy of an item the team also holds.
func artifactCatalogSQL(order, after string) string {
	// Only these fixed values can change the ordering SQL.
	return `select audience,payload,project_name,repository,shared_by,sort_key,sort_title,
			project_key::text as project_key,resource_key::text as resource_key from (
		select '` + audienceTeam + `'::text collate "C" as audience,r.payload,` + artifactMetadataColumns + `,
			sort_key,sort_title,r.project_id as project_key,r.id as resource_key
		from orka.resources r` + artifactMetadataJoins + `
		join orka.members m on m.project_id=r.project_id and m.user_id=$1
		cross join lateral (select
			(case $6 when 'recent' then r.payload->>'updatedAt'
				when 'repository' then lower(coalesce(` + artifactRepository + `,''))
				else lower(r.payload->>'title') end) collate "C" as sort_key,
			lower(r.payload->>'title') collate "C" as sort_title) sorting
		where $12 and p.archived_at is null and p.deleted_at is null and r.payload->>'kind'=$2
		  and r.payload->>'deleted'='false'
		  and ($3='' or r.project_id=nullif($3,'')::uuid)
		  and ($4='' or source.id=nullif($4,'')::uuid or merged_target.id=nullif($4,'')::uuid)
		  and ($5='' or strpos(lower(r.payload->>'title'),lower($5))>0)
		union all
		select '` + audiencePersonal + `'::text collate "C",jsonb_build_object('resourceId',item.id,'projectId',filed.id,
				'kind',item.kind,'title',item.title,'revision',item.revision,'updatedAt',saved.at),
			filed.name,null::text,null::text,sort_key,sort_title,coalesce(filed.id,` + artifactNoProject + `),item.id
		from orka.private_cloud_items item
		left join lateral (` + privateCloudOpenProject + `) filed on true
		cross join lateral (select to_char(item.updated_at at time zone 'UTC','YYYY-MM-DD"T"HH24:MI:SS.MS"Z"') as at) saved
		cross join lateral (select
			(case $6 when 'recent' then saved.at when 'repository' then '' else lower(item.title) end) collate "C" as sort_key,
			lower(item.title) collate "C" as sort_title) sorting
		where $13 and item.owner_id=$1 and item.content is not null and item.kind=$2
		  and (case when $14 then filed.id is null else $3='' or filed.id=nullif($3,'')::uuid end)
		  and ($5='' or strpos(lower(item.title),lower($5))>0)
	) listed
	where ($7='' or (sort_key,sort_title,project_key,resource_key,audience)` + after + `($9,$10,nullif($7,'')::uuid,nullif($8,'')::uuid,$15))
	order by sort_key ` + order + `,sort_title ` + order + `,project_key ` + order + `,resource_key ` + order + `,audience ` + order + ` limit $11`
}

func artifactSummary(resource, metadata Object) Object {
	audience := text(metadata["audience"])
	if audience == "" {
		audience = audienceTeam
	}
	return Object{
		"id": resource["resourceId"], "projectId": resource["projectId"], "sourceId": resource["sourceId"],
		"projectName": metadata["project_name"], "repository": metadata["repository"], "sharedBy": metadata["shared_by"],
		"kind": resource["kind"], "title": resource["title"],
		"updatedAt": resource["updatedAt"], "revision": resource["revision"], "audience": audience,
	}
}

func (s *Store) artifactReadable(q *Queries, user string, resource Object) bool {
	return resource != nil && !flag(resource["deleted"]) && artifactKind(text(resource["kind"])) &&
		accessRanks[text(s.access(q, user, text(resource["projectId"]), resource)["mode"])] >= accessRanks["read"]
}

func (s *Store) artifactForMember(q *Queries, user, project, id string, write bool) Object {
	lock := "for share"
	if write {
		lock = "for update"
	}
	q.One("select id from orka.projects where id=$1 "+lock, project)
	if q.One(`select 1 from orka.projects p join orka.members m on m.project_id=p.id
		where p.id=$1 and m.user_id=$2 and p.archived_at is null and p.deleted_at is null`, project, user) == nil {
		q.Check(artifactUnavailable())
		return nil
	}
	resource := s.resource(q, project, id)
	if !s.artifactReadable(q, user, resource) {
		q.Check(artifactUnavailable())
		return nil
	}
	return resource
}

func (s *Store) artifactContent(q *Queries, resource Object) Object {
	content := Object{"kind": resource["kind"], "title": resource["title"]}
	if text(resource["kind"]) == "session" {
		content["messages"] = s.artifactSessionMessages(q, resource)
		if q.err != nil {
			return nil
		}
		return content
	}
	path := "content.md"
	if text(resource["kind"]) == "skill" {
		path = "SKILL.md"
	}
	value := (Reader{Store: s}).textFile(q, resource, path)
	if !q.Require(!strings.ContainsRune(value, 0), 422, "Resource is not readable text") {
		return nil
	}
	content["text"] = value
	return content
}

func (s *Store) artifactSessionMessages(q *Queries, resource Object) []SessionMessage {
	messages := s.readSession(q, resource)
	size := 0
	for _, message := range messages {
		size += len(message.Text)
	}
	if !q.Require(size <= artifactSessionSize && len(messages) <= 10_000, 413, "Session is too large to read in the Dashboard") {
		return nil
	}
	if messages == nil {
		return []SessionMessage{}
	}
	return messages
}

func (s *Store) artifactDetail(ctx context.Context, user, project, id string) (any, error) {
	return s.transaction(ctx, func(q *Queries) any {
		resource := s.artifactForMember(q, user, project, id, false)
		if resource == nil {
			return nil
		}
		metadata := q.One(`select `+artifactMetadataColumns+` from orka.resources r`+artifactMetadataJoins+`
			where r.project_id=$1 and r.id=$2`, project, id)
		result := merge(artifactSummary(resource, metadata), s.artifactContent(q, resource))
		result["canManageLink"] = s.artifactLinkAllowed(q, user, resource)
		linkVersion := s.artifactLinkVersion(q, resource)
		result["linkActive"] = linkVersion != nil
		result["linkVersion"] = linkVersion
		return result
	})
}

func (s *Store) artifactLinkAllowed(q *Queries, user string, resource Object) bool {
	project := text(resource["projectId"])
	member := q.One(`select m.role from orka.members m join orka.projects p on p.id=m.project_id
		where m.project_id=$1 and m.user_id=$2 and p.archived_at is null and p.deleted_at is null`, project, user)
	if member == nil {
		return false
	}
	if member["role"] == "owner" {
		return true
	}
	if resource["owner"] != user {
		return false
	}
	access := s.access(q, user, project, resource)
	// An add-only role can publish its own resources. A specific restriction
	// still takes precedence over that role's permission to add.
	if text(access["mode"]) == "publish" {
		return true
	}
	return text(access["mode"]) == "read" && text(access["create"]) == "publish" &&
		q.One("select 1 from orka.resource_access where project_id=$1 and resource_id=$2 and user_id=$3", project, resource["resourceId"], user) == nil
}

func (s *Store) artifactLinkUsable(q *Queries, link, resource Object) bool {
	return resource != nil && !flag(resource["deleted"]) && artifactKind(text(resource["kind"])) &&
		number(resource["revision"]) == number(link["revision"]) && s.artifactLinkAllowed(q, text(link["publisher"]), resource)
}

func (s *Store) artifactLinkVersion(q *Queries, resource Object) any {
	link := q.One("select publisher,revision,link_version from orka.artifact_links where project_id=$1 and resource_id=$2",
		resource["projectId"], resource["resourceId"])
	if link == nil || !s.artifactLinkUsable(q, link, resource) {
		return nil
	}
	return link["link_version"]
}

// Permission and context changes already serialize on the project row. Revoke
// in that transaction so later permission restoration can't revive a capability
// URL even when nobody tried to use it while access was denied.
func (s *Store) pruneArtifactLinks(q *Queries, project string) {
	// A link lasts while its publisher may share it, whoever changed the project.
	defer q.asAccount()()
	links := q.Rows(`select l.resource_id,l.revision,l.publisher,r.payload from orka.artifact_links l
		join orka.resources r on r.project_id=l.project_id and r.id=l.resource_id where l.project_id=$1`, project)
	removed := []string{}
	for _, link := range links {
		if !s.artifactLinkUsable(q, link, object(link["payload"])) {
			removed = append(removed, text(link["resource_id"]))
		}
	}
	if len(removed) > 0 {
		q.Exec("delete from orka.artifact_links where project_id=$1 and resource_id=any($2::uuid[])", project, removed)
	}
}

func (s *Store) artifactLink(ctx context.Context, user, project, id string, revision int64, mutation Object, origin string) (any, bool, error) {
	var changed bool
	result, err := s.transaction(ctx, func(q *Queries) any {
		resource := s.artifactForMember(q, user, project, id, mutation != nil)
		if resource == nil || !q.Require(s.artifactLinkAllowed(q, user, resource), 403, "You can’t manage a public link for this artifact") {
			return nil
		}
		if !q.Require(revision == 0 || number(resource["revision"]) == revision, 409, "Artifact changed. Review the latest version before sharing.") {
			return nil
		}
		linkVersion := s.artifactLinkVersion(q, resource)
		if mutation == nil {
			return Object{"active": linkVersion != nil, "linkVersion": linkVersion}
		}
		if !q.Require(linkVersion == mutation["linkVersion"], 409, "Public link changed. Refresh and try again.") {
			return nil
		}
		if mutation["action"] == "revoke" {
			deleted := q.Exec("delete from orka.artifact_links where project_id=$1 and resource_id=$2", project, id)
			changed = linkVersion != nil && deleted != 0
			return Object{"active": false, "linkVersion": nil}
		}
		s.artifactContent(q, resource)
		if q.err != nil {
			return nil
		}
		token, err := randomToken(32)
		if !q.Check(err) {
			return nil
		}
		linkVersion = newID()
		changed = q.Exec(`insert into orka.artifact_links(project_id,resource_id,revision,publisher,token_hash,link_version)
			values($1,$2,$3,$4,$5,$6) on conflict(project_id,resource_id)
			do update set revision=excluded.revision,publisher=excluded.publisher,token_hash=excluded.token_hash,link_version=excluded.link_version`,
			project, id, resource["revision"], user, bytesHash([]byte(token)), linkVersion) != 0
		return Object{"active": true, "linkVersion": linkVersion, "url": origin + "/share/" + token}
	})
	return result, err == nil && changed, err
}

func (s *Store) publicArtifact(ctx context.Context, token string) (any, error) {
	if !validDigest(token) {
		return nil, artifactUnavailable()
	}
	hash := bytesHash([]byte(token))
	result, err := s.transaction(ctx, func(q *Queries) any {
		link := q.One("select project_id from orka.artifact_links where token_hash=$1", hash)
		if link == nil {
			return nil
		}
		project := text(link["project_id"])
		q.One("select id from orka.projects where id=$1 for share", project)
		// Re-read the token after locking so an in-flight revoke or replacement
		// cannot race the authorization and read of the current revision.
		link = q.One("select resource_id,revision,publisher from orka.artifact_links where token_hash=$1", hash)
		if link == nil {
			return nil
		}
		resource := s.resource(q, project, text(link["resource_id"]))
		if !s.artifactLinkUsable(q, link, resource) {
			return nil
		}
		return s.artifactContent(q, resource)
	})
	if err != nil {
		if failure, ok := err.(*HTTPError); ok && (failure.Status == 413 || failure.Status == 422) {
			return nil, artifactUnavailable()
		}
		return nil, err
	}
	if result == nil {
		return nil, artifactUnavailable()
	}
	return result, nil
}

func (a *API) artifactRequest(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	s, origin := a.Store, a.Settings.DashboardURL
	query := r.URL.Query()
	if r.URL.Path == artifactsPath && r.Method == http.MethodGet {
		filter, err := parseArtifactCatalogFilter(query)
		if err != nil {
			return nil, err
		}
		return s.artifactCatalog(r.Context(), user, filter)
	}
	if r.URL.Path == artifactLinksPath && r.Method == http.MethodPost {
		raw, err := readBytes(w, r, 2048)
		if err != nil {
			return nil, err
		}
		decoded, err := decode(raw)
		if err != nil {
			return nil, err
		}
		input, err := parseObject(decoded, map[string]Field{
			"projectId": uuidField(), "resourceId": uuidField(),
			"revision": intField(1), "action": enumField("create", "revoke"), "linkVersion": nullable(uuidField()),
		})
		if err != nil {
			return nil, err
		}
		result, changed, err := s.artifactLink(r.Context(), user, text(input["projectId"]), text(input["resourceId"]), number(input["revision"]), input, origin)
		if changed {
			source := sourceAPI
			if fromDashboard(r) {
				source = sourceDashboard
			}
			event := publicLinkCreated
			if input["action"] == "revoke" {
				event = publicLinkRevoked
			} else if input["linkVersion"] != nil {
				event = "public_link_replaced"
			}
			a.analytics.trackUsage(source, user, "", time.Now(), usageSignal{event: event})
		}
		return result, err
	}
	if r.Method == http.MethodGet {
		project, resource := query.Get("projectId"), query.Get("resourceId")
		if !validUUID(project) || !validUUID(resource) {
			return nil, artifactUnavailable()
		}
		if r.URL.Path == artifactDetailPath {
			return s.artifactDetail(r.Context(), user, project, resource)
		}
		if r.URL.Path == artifactLinksPath {
			var revision int64
			if query.Has("revision") {
				var err error
				revision, err = strconv.ParseInt(query.Get("revision"), 10, 64)
				if err != nil || revision <= 0 || revision > 9007199254740991 {
					return nil, bad("Invalid artifact revision")
				}
			}
			result, _, err := s.artifactLink(r.Context(), user, project, resource, revision, nil, origin)
			return result, err
		}
	}
	return nil, artifactUnavailable()
}
