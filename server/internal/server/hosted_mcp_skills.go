package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"errors"
	"log"
	"net/http"
	"path"
	"slices"
	"strings"
	"unicode/utf8"
)

// The MCP Skills extension lets a host install skills from a server:
// skills/list and skills/get describe each skill with a digest of every
// file, and resources/read serves the files. Hosted MCP serves the team
// skills of a connection that can read skills, never Only me ones, and never
// a skill with a script.
const (
	hostedMCPSkillsExtension = "io.modelcontextprotocol/skills"
	// hostedMCPSkillListLimit caps skills/list at the newest skills.
	hostedMCPSkillListLimit = 100
	// hostedMCPSkillScanLimit bounds the work of skills/list: it looks at no
	// more than the newest skills of the connection's projects, served or not.
	hostedMCPSkillScanLimit = 1_000
	// hostedMCPSkillListReadLimit bounds the SKILL.md bytes one skills/list
	// reads, newest first. It counts the sizes in the manifests, so the answer
	// doesn't depend on what the cache holds.
	hostedMCPSkillListReadLimit = 16 << 20
	// The extension's limits for one skill. skills/list leaves out a skill
	// over either, and skills/get still serves it.
	hostedMCPSkillFileLimit = 512
	hostedMCPSkillByteLimit = 16 << 20
	// How long, in milliseconds, a host may keep a skill's description.
	hostedMCPSkillTTL = 60_000
)

// hostedMCPSkill is a team skill as the extension serves it.
type hostedMCPSkill struct {
	project, id string
	revision    int64
	// entry is its description for skills/list and skills/get: the URI of
	// its SKILL.md, its frontmatter, and its files.
	entry Object
	// files holds each served manifest file by the URI resources/read serves
	// it at.
	files map[string]Object
	// listable says it is within the extension's limits.
	listable bool
}

// skillMarkdownSize is the size of a skill's SKILL.md, from its manifest.
func skillMarkdownSize(resource Object) int64 {
	for _, file := range array(resource["files"]) {
		if field(file, "path") == "SKILL.md" {
			return number(field(file, "size"))
		}
	}
	return 0
}

// skillFilesServed says, from a skill's manifest alone, whether the
// extension serves it: no file is a script or over 1,000,000 bytes, which
// get_skill_file won't serve. listable says it is also within the
// extension's limits. Operating-system metadata is never served, so it counts
// for neither.
func skillFilesServed(files []any) (served, listable bool) {
	count, total := 0, int64(0)
	for _, file := range withoutOSMetadata(files) {
		filePath, executable := text(field(file, "path")), flag(field(file, "executable"))
		size := number(field(file, "size"))
		if skillScript(filePath, size, executable) || size > 1_000_000 {
			return false, false
		}
		count++
		total += size
	}
	return true, count <= hostedMCPSkillFileLimit && total <= hostedMCPSkillByteLimit
}

// servableSkill returns a team skill the reader can read whose files the
// extension serves, without reading any of them.
func (r Reader) servableSkill(q *Queries, project, id string) Object {
	resource := r.readable(q, project, id)
	if resource == nil || resource["kind"] != "skill" {
		return nil
	}
	if served, _ := skillFilesServed(array(resource["files"])); !served {
		return nil
	}
	return resource
}

// servedSkill describes a team skill with the frontmatter of its SKILL.md,
// from the manifest list_skills describes, which leaves out operating-system
// metadata. It returns nil for a skill that isn't served: its files aren't,
// or its frontmatter breaks the rules the extension holds a skill to.
func servedSkill(project, id string, resource Object, frontmatter skillFrontmatter) *hostedMCPSkill {
	served, listable := skillFilesServed(array(resource["files"]))
	manifest := []Object{}
	for _, file := range array(resource["files"]) {
		manifest = append(manifest, object(file))
	}
	described := Object{}
	authority, resourceID := text(resource["projectId"]), text(resource["resourceId"])
	describeSkill(described, manifest, frontmatter, authority, resourceID)
	if !served || described["uri"] == nil {
		return nil
	}
	skill := &hostedMCPSkill{project: project, id: id, revision: number(resource["revision"]), files: map[string]Object{}, listable: listable}
	resources := []Object{}
	for _, file := range array(described["files"]) {
		uri := skillURI(append([]string{authority, resourceID, frontmatter.Name}, strings.Split(text(field(file, "path")), "/")...)...)
		resources = append(resources, Object{"uri": uri, "digest": "sha256:" + text(field(file, "sha256")), "size": number(field(file, "size"))})
		skill.files[uri] = object(file)
	}
	skill.entry = Object{"uri": described["uri"], "frontmatter": described["frontmatter"], "resources": resources}
	return skill
}

// hostedMCPSkillList answers skills/list with the newest served skills
// across the connection's projects, as one page.
func (a *API) hostedMCPSkillList(ctx context.Context, origin string, grant hostedMCPGrant, params Object) (Object, *hostedMCPModernFailure) {
	if params["cursor"] != nil {
		return nil, &hostedMCPModernFailure{-32602, "Invalid cursor", nil}
	}
	reader := Reader{a.Store, grant.user, origin}
	type candidate struct {
		project, id string
		resource    Object
	}
	// Under the project locks, find the newest skills the user can read
	// whose manifests the extension can list. No file is read yet.
	found, err := a.Store.transaction(ctx, func(q *Queries) any {
		// Lock the projects in a stable order, as the other readers do, and
		// pass over one the user has left, or that was archived or deleted,
		// since the token was checked.
		projects := []string{}
		for _, project := range slices.Sorted(slices.Values(grant.projects)) {
			row := q.One(`select p.archived_at,p.deleted_at from orka.projects p join orka.members m on m.project_id=p.id
				where p.id=$1 and m.user_id=$2 for share of p`, project, grant.user)
			if denialOf(row) == "" {
				projects = append(projects, project)
			}
		}
		// The locks keep each project's permission inputs stable, so its
		// checks share one cache, as a pull's do, seeded with the skills the
		// scan read.
		saved := q.pullPermissions
		defer func() { q.pullPermissions = saved }()
		caches := map[string]*pullPermissions{}
		candidates := []candidate{}
		for _, row := range q.Rows(`select project_id::text as project,id::text as id,payload from orka.resources
			where project_id=any($1::text[]::uuid[]) and payload->>'kind'='skill' and payload->>'deleted'='false'
			order by payload->>'updatedAt' collate "C" desc nulls last,project_id::text collate "C" desc,id::text collate "C" desc
			limit $2`, projects, hostedMCPSkillScanLimit) {
			if _, listable := skillFilesServed(array(field(row["payload"], "files"))); !listable {
				continue
			}
			project, id := text(row["project"]), text(row["id"])
			if caches[project] == nil {
				caches[project] = newPermissionCache(grant.user, project)
			}
			caches[project].resources[id] = Object{"payload": row["payload"]}
			q.pullPermissions = caches[project]
			if resource := reader.servableSkill(q, project, id); resource != nil {
				candidates = append(candidates, candidate{project, id, resource})
			}
		}
		return candidates
	})
	if err != nil {
		return nil, hostedMCPSkillsFailed("skills/list", err)
	}
	// Then read their SKILL.md files from the blob store alone, with no
	// transaction: each by the hash in the manifest its entry describes,
	// which fixes the bytes.
	blobs := &Queries{ctx: ctx}
	candidates, _ := found.([]candidate)
	listed, read := []Object{}, int64(0)
	for _, c := range candidates {
		if len(listed) == hostedMCPSkillListLimit {
			break
		}
		// Stop before the SKILL.md that would take the call past its budget.
		read += skillMarkdownSize(c.resource)
		if read > hostedMCPSkillListReadLimit {
			break
		}
		if skill := servedSkill(c.project, c.id, c.resource, reader.teamSkillFrontmatter(blobs, c.resource)); skill != nil && skill.listable {
			listed = append(listed, skill.entry)
		}
	}
	return Object{"skills": listed, "ttlMs": hostedMCPSkillTTL, "cacheScope": "private"}, nil
}

// hostedMCPSkillGet answers skills/get for every skill the extension serves,
// listed or not.
func (a *API) hostedMCPSkillGet(ctx context.Context, origin string, grant hostedMCPGrant, params Object) (Object, *hostedMCPModernFailure) {
	uri, named := params["uri"].(string)
	if !named {
		return nil, &hostedMCPModernFailure{-32602, "Invalid params: uri must be a string", nil}
	}
	entry, err := a.hostedMCPSkillAt(ctx, Reader{a.Store, grant.user, origin}, grant, uri, func(_ *Queries, skill *hostedMCPSkill) any {
		if skill.entry["uri"] != uri {
			return nil
		}
		return skill.entry
	})
	if err != nil {
		return nil, hostedMCPSkillsFailed("skills/get", err)
	}
	if entry == nil {
		return nil, &hostedMCPModernFailure{-32602, "No skill is served at " + uri, nil}
	}
	return Object{"skill": entry, "ttlMs": hostedMCPSkillTTL, "cacheScope": "private"}, nil
}

// hostedMCPSkillRead answers resources/read for a file of a served skill,
// read whole through get_skill_file's reader at the revision the skill's
// description has. The URI must be one the description lists, exactly.
func (a *API) hostedMCPSkillRead(ctx context.Context, origin string, grant hostedMCPGrant, params Object) (Object, *hostedMCPModernFailure) {
	uri, _ := params["uri"].(string)
	reader := Reader{a.Store, grant.user, origin}
	contents, err := a.hostedMCPSkillAt(ctx, reader, grant, uri, func(q *Queries, skill *hostedMCPSkill) any {
		file := skill.files[uri]
		if file == nil {
			return nil
		}
		filePath := text(file["path"])
		content, read := a.hostedMCPTeamSkillFile(q, reader, skill.project, skill.id, skill.revision, filePath)
		if read == nil {
			return nil
		}
		return hostedMCPSkillContent(uri, filePath, content)
	})
	if err != nil {
		return nil, hostedMCPSkillsFailed("resources/read", err)
	}
	if contents == nil {
		return nil, &hostedMCPModernFailure{-32602, "Resource not found", Object{"uri": params["uri"]}}
	}
	// A new revision changes the bytes at the same URI, so a read is never
	// fresh for long.
	return Object{"contents": []any{contents}, "ttlMs": 0, "cacheScope": "private"}, nil
}

// hostedMCPSkillAt finds the served skill a skill:// URI's project and ID
// name, and calls use with it in the same transaction. It returns nil when
// they name no skill the connection is served.
func (a *API) hostedMCPSkillAt(ctx context.Context, reader Reader, grant hostedMCPGrant, uri string, use func(*Queries, *hostedMCPSkill) any) (any, error) {
	rest, scheme := strings.CutPrefix(uri, "skill://")
	segments := strings.Split(rest, "/")
	if !scheme || len(segments) < 4 || !grant.allows("skill") {
		return nil, nil
	}
	project, id := strings.ToLower(segments[0]), strings.ToLower(segments[1])
	if !validUUID(project) || !validUUID(id) || !includes(grant.projects, project) {
		return nil, nil
	}
	found := false
	result, err := reader.scoped(ctx, project, func(q *Queries) any {
		resource := reader.servableSkill(q, project, id)
		if resource == nil {
			return nil
		}
		skill := servedSkill(project, id, resource, reader.teamSkillFrontmatter(q, resource))
		if skill == nil {
			return nil
		}
		found = true
		return use(q, skill)
	})
	if _, refused := errors.AsType[*HTTPError](err); refused && !found {
		// The user left the project, or it was archived or deleted.
		return nil, nil
	}
	return result, err
}

// hostedMCPSkillContent is a skill file as resources/read serves it. Like
// get_skill_file, it serves UTF-8 without NUL as text, byte for byte, and
// other files in Base64.
func hostedMCPSkillContent(uri, filePath string, content []byte) Object {
	if utf8.Valid(content) && bytes.IndexByte(content, 0) < 0 {
		mimeType := "text/plain"
		if strings.EqualFold(path.Ext(filePath), ".md") {
			mimeType = "text/markdown"
		}
		return Object{"uri": uri, "mimeType": mimeType, "text": string(content)}
	}
	mimeType := http.DetectContentType(content)
	if strings.HasPrefix(mimeType, "text/") {
		// Sniffing calls bytes text that aren't valid UTF-8.
		mimeType = "application/octet-stream"
	}
	return Object{"uri": uri, "mimeType": mimeType, "blob": base64.StdEncoding.EncodeToString(content)}
}

// hostedMCPSkillsFailed logs a failure that isn't the client's, which the
// client gets as an internal error.
func hostedMCPSkillsFailed(method string, err error) *hostedMCPModernFailure {
	log.Printf("hosted_mcp_skills_failed method=%s err=%v", method, err)
	return &hostedMCPModernFailure{-32603, "Internal error", nil}
}
