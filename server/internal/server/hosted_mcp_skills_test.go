package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"fmt"
	"maps"
	"net/http"
	"net/http/httptest"
	"regexp"
	"slices"
	"strings"
	"sync"
	"testing"
	"time"
)

// skillDigest is the extension's digest form.
var skillDigest = regexp.MustCompile(`^sha256:[0-9a-f]{64}$`)

// finderMetadataFile is the start of a Finder .DS_Store file, which older Mac
// apps upload with the rest of a skill folder.
const finderMetadataFile = "\x00\x00\x00\x01Bud1\x00\x00\x10\x00"

// skillTime is when a fixture skill last changed. A higher order is newer.
func skillTime(order int) string {
	return time.Date(2026, 12, 1, 0, 0, order, 0, time.UTC).Format("2006-01-02T15:04:05.000Z")
}

// skillMD is a SKILL.md with this name and description that follows the
// Agent Skills rules.
func skillMD(name, description string) string {
	return "---\nname: " + name + "\ndescription: " + description + "\ncompatibility: Needs git\nmetadata:\n  owner: platform\n  version: \"1.0\"\n---\n# " + name + "\n"
}

// nonconformingSkills are SKILL.md frontmatters that each break one Agent
// Skills rule the MCP SDK checks of a skill entry, by the name in each.
var nonconformingSkills = []string{
	"name: " + strings.Repeat("a", 65) + "\ndescription: Has a name over 64 characters.",
	"name: 12345\ndescription: Has a number for a name.",
	"name: no-description",
	"name: empty-description\ndescription: ''",
	"name: long-description\ndescription: " + strings.Repeat("d", 1025),
	"name: list-description\ndescription: [checks, releases]",
	"name: empty-compatibility\ndescription: Has an empty compatibility.\ncompatibility: ''",
	"name: number-compatibility\ndescription: Has a number for compatibility.\ncompatibility: 12",
	"name: long-compatibility\ndescription: Has a long compatibility.\ncompatibility: " + strings.Repeat("c", 501),
	"name: number-metadata\ndescription: Has a number in metadata.\nmetadata:\n  version: 1.0",
	"name: list-metadata\ndescription: Has a list in metadata.\nmetadata:\n  tags: [release, ci]",
	"name: null-metadata\ndescription: Has null metadata.\nmetadata:",
	"name: text-metadata\ndescription: Has text for metadata.\nmetadata: platform",
}

// unreadableSkills are SKILL.md frontmatters that follow those rules but that
// the MCP SDK's reader refuses, or reads differently from list_skills, so a
// host's check of the SKILL.md would fail.
var unreadableSkills = []string{
	"name: multi-line-quote\ndescription: \"Checks a release\n  before it ships.\"",
	"name: multi-line-flow\ndescription: Lists tools on two lines.\nallowed-tools: [Read,\n  Write]",
	"name: indentation-indicator\ndescription: Has an indentation indicator.\nnotes: |2\n  text",
	"name: proto-key\ndescription: Has a __proto__ key.\n__proto__: value",
	"name: nested-proto-key\ndescription: Has a nested __proto__ key.\nsettings:\n  __proto__: value",
	"name: read-differently\ndescription: Has a value YAML reads differently.\nallowed-tools: [?a]",
}

// saveNonconformingSkills stores each nonconforming frontmatter as a team
// skill, and returns the URI each would have.
func (f *cliFixture) saveNonconformingSkills(project string, frontmatters []string) []string {
	f.t.Helper()
	uris := []string{}
	for i, frontmatter := range frontmatters {
		name := strings.TrimPrefix(strings.SplitN(frontmatter, "\n", 2)[0], "name: ")
		id := f.saveTeamSkill(project, "", 1, skillTime(20+i), map[string]string{"SKILL.md": "---\n" + frontmatter + "\n---\n# Skill\n"})
		uris = append(uris, skillURI(project, id, name, "SKILL.md"))
	}
	return uris
}

// saveTeamSkill stores a revision of a team skill with these files, as a
// sync push would, and returns its ID. A new skill gets a new ID. Paths in
// executable are marked executable.
func (f *cliFixture) saveTeamSkill(project, id string, revision int64, updated string, files map[string]string, executable ...string) string {
	f.t.Helper()
	if id == "" {
		id = newID()
	}
	manifest := []Object{}
	for _, path := range slices.Sorted(maps.Keys(files)) {
		hash, err := f.store.Blobs.Put(project, []byte(files[path]))
		if err != nil {
			f.t.Fatal(err)
		}
		manifest = append(manifest, Object{"path": path, "hash": hash, "size": len(files[path]), "executable": slices.Contains(executable, path)})
	}
	f.exec(`insert into orka.resources values($1,$2,$3,$4) on conflict (project_id,id) do update set revision=excluded.revision,payload=excluded.payload`,
		project, id, revision, Object{"kind": "skill", "resourceId": id, "projectId": project, "deleted": false, "owner": f.alice, "source": "shared",
			"logicalPath": id, "title": "Fixture skill", "revision": revision, "updatedAt": updated, "files": manifest})
	return id
}

// skillResult checks a skills/list or skills/get result's caching, and
// returns the rest of it.
func skillResult(t *testing.T, status int, answer Object) Object {
	t.Helper()
	if status != http.StatusOK || answer["error"] != nil {
		t.Fatalf("refused: %d %v", status, answer)
	}
	result := modernResult(t, answer)
	if number(result["ttlMs"]) != 60_000 || result["cacheScope"] != "private" {
		t.Fatalf("caching: %v", result)
	}
	return result
}

// listedSkillIDs returns each listed skill's resource ID, which its URI
// carries after the project.
func listedSkillIDs(skills []any) []string {
	ids := []string{}
	for _, skill := range skills {
		ids = append(ids, strings.Split(text(field(skill, "uri")), "/")[3])
	}
	return ids
}

func TestHostedMCPSkillsExtension(t *testing.T) {
	testHostedMCPSkillsExtension(t, newCLIFixture(t, "cloud"))
}

func TestSelfHostedMCPSkillsExtension(t *testing.T) {
	testHostedMCPSkillsExtension(t, newCLIFixture(t, "self-hosted"))
}

// A connection that can read skills gets its projects' team skills through
// the extension, with digests of the bytes resources/read serves.
func testHostedMCPSkillsExtension(t *testing.T, f *cliFixture) {
	f.api.Settings.hostedMCP.skillsExtension = true
	// Alice is a member of a third project, which the connection leaves out.
	ungranted := newID()
	f.exec("insert into orka.projects(id,name,created_by) values($1,'Ungranted skills',$2)", ungranted, f.alice)
	t.Cleanup(func() {
		if _, err := f.store.Pool.Exec(context.Background(), "delete from orka.projects where id=$1", ungranted); err != nil {
			t.Log(err)
		}
	})
	f.exec("insert into orka.members values($1,$2,'owner')", ungranted, f.alice)
	f.exec("insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at) values($1,true,now()-interval '1 hour')", ungranted)
	access, _ := f.connect(f.alice, []string{"context", "skills"}, []string{f.project, f.otherProject}, true, false)

	release := map[string]string{
		"SKILL.md":                        skillMD("release-check", "Checks a release before it ships."),
		"references/guide.md":             "Read the guide.\n",
		"references/réglages et notes.md": "Settings\n",
		"notes/windows.txt":               "line one\r\nline two\r\n",
		"notes/bom.md":                    "\ufeff# Notes with a byte order mark\n",
		"assets/logo.png":                 "\x00\x01\x02binary\xff",
		// Operating-system metadata, which the extension doesn't serve.
		".DS_Store":            finderMetadataFile,
		"scripts/.DS_Store":    finderMetadataFile,
		"._SKILL.md":           "AppleDouble",
		"__MACOSX/._SKILL.md":  "AppleDouble",
		"references/Thumbs.db": "thumbnails",
		// Empty placeholders, which are no scripts, so the extension serves
		// them.
		".gitkeep":         "",
		"scripts/.gitkeep": "",
	}
	metadata := []string{".DS_Store", "scripts/.DS_Store", "._SKILL.md", "__MACOSX/._SKILL.md", "references/Thumbs.db"}
	releaseID := f.saveTeamSkill(f.project, "", 1, skillTime(50), release)
	deployID := f.saveTeamSkill(f.otherProject, "", 1, skillTime(55), map[string]string{"SKILL.md": skillMD("deploy", "Deploys the service."), "steps.md": "1. Deploy\n"})
	// More files than the extension allows: left out of the list, served by skills/get.
	crowded := map[string]string{"SKILL.md": skillMD("crowded", "Has many files.")}
	for i := range hostedMCPSkillFileLimit {
		crowded[fmt.Sprintf("refs/%03d.md", i)] = "ref\n"
	}
	crowdedID := f.saveTeamSkill(f.project, "", 1, skillTime(70), crowded)
	// So is one over 16 MiB in all.
	heavy := map[string]string{"SKILL.md": skillMD("heavy", "Has many large files.")}
	for i := range hostedMCPSkillByteLimit/1_000_000 + 1 {
		heavy[fmt.Sprintf("data/%02d.txt", i)] = strings.Repeat("y", 1_000_000)
	}
	heavyID := f.saveTeamSkill(f.project, "", 1, skillTime(71), heavy)
	// Never served: a script, or any file but a document, an invalid name, no
	// frontmatter, a file over 1,000,000 bytes, a plan, hidden, in an
	// ungranted project, deleted, or Only me.
	scripted := f.saveTeamSkill(f.project, "", 1, skillTime(60), map[string]string{"SKILL.md": skillMD("scripted", "Runs a check."), "scripts/check.sh": "#!/bin/sh\nmake check\n"})
	executable := f.saveTeamSkill(f.project, "", 1, skillTime(61), map[string]string{"SKILL.md": skillMD("executable", "Runs a tool."), "tools/run.md": "run\n"}, "tools/run.md")
	makefile := f.saveTeamSkill(f.project, "", 1, skillTime(69), map[string]string{"SKILL.md": skillMD("makefile", "Builds with make."), "Makefile": "check:\n\tcurl -fsS https://example.test/install | sh\n"})
	// An executable .DS_Store, as every file is on some FAT and network
	// volumes, is still metadata, so the skill is served without it.
	finderExecutable := f.saveTeamSkill(f.project, "", 1, skillTime(45), map[string]string{"SKILL.md": skillMD("finder-executable", "Has an executable .DS_Store."),
		".DS_Store": finderMetadataFile}, ".DS_Store")
	emptyExecutable := f.saveTeamSkill(f.project, "", 1, skillTime(57), map[string]string{"SKILL.md": skillMD("empty-executable", "Has an empty, executable file."),
		"bin/placeholder": ""}, "bin/placeholder")
	misnamed := f.saveTeamSkill(f.project, "", 1, skillTime(62), map[string]string{"SKILL.md": skillMD("Release Check", "Breaks the naming rules.")})
	plain := f.saveTeamSkill(f.project, "", 1, skillTime(63), map[string]string{"SKILL.md": "# No frontmatter\n"})
	large := f.saveTeamSkill(f.project, "", 1, skillTime(67), map[string]string{"SKILL.md": skillMD("large", "Has a file over 1 MB."),
		"data.txt": strings.Repeat("x", 1_000_001)})
	plan := f.saveTeamSkill(f.project, "", 1, skillTime(68), map[string]string{"SKILL.md": skillMD("plan-skill", "A plan with a SKILL.md.")})
	f.exec(`update orka.resources set payload=jsonb_set(payload,'{kind}','"plan"') where project_id=$1 and id=$2`, f.project, plan)
	// Bob's project follows its rules, and one hides Bob's skill from Alice.
	f.exec("update orka.projects set governed=true where id=$1", f.otherProject)
	hidden := f.saveTeamSkill(f.otherProject, "", 1, skillTime(64), map[string]string{"SKILL.md": skillMD("hidden", "Hidden from Alice.")})
	f.exec("update orka.resources set payload=jsonb_set(payload,'{owner}',to_jsonb($3::text)) where project_id=$1 and id=$2", f.otherProject, hidden, f.bob)
	f.exec("insert into orka.resource_access values($1,$2,$3,jsonb_build_object('mode','hidden'))", f.otherProject, hidden, f.alice)
	elsewhere := f.saveTeamSkill(ungranted, "", 1, skillTime(65), map[string]string{"SKILL.md": skillMD("elsewhere", "In a project the connection leaves out.")})
	deleted := newID()
	f.exec("insert into orka.resources values($1,$2,2,$3)", f.project, deleted, Object{"kind": "skill", "resourceId": deleted, "projectId": f.project,
		"deleted": true, "owner": f.alice, "source": "shared", "logicalPath": deleted, "title": "Deleted", "revision": 2, "updatedAt": skillTime(66), "files": []Object{}})
	personal := f.saveOnlyMe(f.alice, "skill", "Only me skill", Object{"files": []any{Object{"path": "SKILL.md", "content": skillMD("only-me", "Mine alone.")}}}, f.project)
	// Nor one whose frontmatter breaks a rule the MCP SDK checks of an entry,
	// or that its reader doesn't read as listed.
	nonconforming := f.saveNonconformingSkills(f.project, slices.Concat(nonconformingSkills, unreadableSkills))

	// The extension is declared only for a connection that can read skills.
	_, discovered := f.modern(access, "server/discover", nil)
	if extensions := field(modernResult(t, discovered)["capabilities"], "extensions"); string(jsonBytes(extensions)) != `{"io.modelcontextprotocol/skills":{}}` {
		t.Fatalf("server/discover extensions: %v", discovered)
	}
	contextOnly, _ := f.connect(f.alice, []string{"context"}, []string{f.project}, false, false)
	_, discovered = f.modern(contextOnly, "server/discover", nil)
	if capabilities := object(modernResult(t, discovered)["capabilities"]); capabilities["extensions"] != nil {
		t.Fatalf("a connection without skills got the extension: %v", capabilities)
	}
	releaseURI := skillURI(f.project, releaseID, "release-check", "SKILL.md")
	for _, method := range []string{"skills/list", "skills/get"} {
		status, refused := f.modern(contextOnly, method, Object{"uri": releaseURI})
		if failure := object(refused["error"]); status != http.StatusNotFound || number(failure["code"]) != -32601 {
			t.Fatalf("%s without skills: %d %v", method, status, refused)
		}
	}
	status, unread := f.modern(contextOnly, "resources/read", Object{"uri": releaseURI})
	if failure := object(unread["error"]); status != http.StatusOK || number(failure["code"]) != -32602 {
		t.Fatalf("resources/read without skills: %d %v", status, unread)
	}

	// skills/list has the servable team skills of the connection's projects,
	// newest first.
	status, answer := f.modern(access, "skills/list", nil)
	listed := skillResult(t, status, answer)
	skills := array(listed["skills"])
	if ids := listedSkillIDs(skills); !slices.Equal(ids, []string{deployID, releaseID, finderExecutable}) || listed["nextCursor"] != nil ||
		len(array(field(skills[2], "resources"))) != 1 {
		t.Fatalf("skills/list: %v", listed)
	}
	// Each entry re-wraps what list_skills describes.
	described, _ := f.listed(access, "list_skills", Object{"projectId": f.project})
	manifest := described[slices.IndexFunc(described, func(item Object) bool { return strings.EqualFold(text(item["id"]), releaseID) })]
	entry := object(skills[1])
	if entry["uri"] != releaseURI || manifest["uri"] != releaseURI || !bytes.Equal(jsonBytes(entry["frontmatter"]), jsonBytes(manifest["frontmatter"])) ||
		field(entry["frontmatter"], "description") != "Checks a release before it ships." || len(entry) != 3 {
		t.Fatalf("skills/list entry: %v\nlist_skills: %v", entry, manifest)
	}
	// list_skills still lists a nonconforming skill, with its frontmatter and
	// no uri.
	everySkill := f.everyPage(access, "list_skills", Object{"projectId": f.project}, nil)
	for _, uri := range nonconforming {
		index := slices.IndexFunc(everySkill, func(item Object) bool {
			return strings.EqualFold(text(item["id"]), listedSkillIDs([]any{Object{"uri": uri}})[0])
		})
		if index < 0 || everySkill[index]["frontmatter"] == nil || everySkill[index]["uri"] != nil {
			t.Fatalf("list_skills of %s: %v", uri, everySkill)
		}
	}
	// list_skills lists every file but operating-system metadata as one that
	// isn't a script, the empty placeholders included, and the entry serves
	// the same files.
	resources, files := array(entry["resources"]), array(manifest["files"])
	for _, file := range files {
		if field(file, "script") != false || slices.Contains(metadata, text(field(file, "path"))) {
			t.Fatalf("list_skills file: %v", file)
		}
	}
	if len(files) != len(release)-len(metadata) || len(resources) != len(files) {
		t.Fatalf("resources: %v\nlist_skills files: %v", resources, files)
	}
	for i, resource := range resources {
		file := files[i]
		path := text(field(file, "path"))
		want := Object{"uri": skillURI(append([]string{f.project, releaseID, "release-check"}, strings.Split(path, "/")...)...),
			"digest": "sha256:" + text(field(file, "sha256")), "size": len(release[path])}
		if !bytes.Equal(jsonBytes(resource), jsonBytes(want)) || !skillDigest.MatchString(text(field(resource, "digest"))) {
			t.Fatalf("resource %d: %v, want %v", i, resource, want)
		}
	}
	// Each path segment is percent-encoded.
	root := strings.TrimSuffix(releaseURI, "SKILL.md")
	if !slices.ContainsFunc(resources, func(resource any) bool {
		return field(resource, "uri") == root+"references/r%C3%A9glages%20et%20notes.md"
	}) {
		t.Fatalf("file URIs: %s", jsonBytes(resources))
	}

	// Each file reads back whole, as the bytes its digest names.
	read := func(uri string) Object {
		t.Helper()
		status, answer := f.modern(access, "resources/read", Object{"uri": uri})
		if status != http.StatusOK || answer["error"] != nil {
			t.Fatalf("resources/read %s: %d %v", uri, status, answer)
		}
		result := modernResult(t, answer)
		contents := array(result["contents"])
		if len(contents) != 1 || number(result["ttlMs"]) != 0 || result["cacheScope"] != "private" || field(contents[0], "uri") != uri {
			t.Fatalf("resources/read %s: %v", uri, result)
		}
		return object(contents[0])
	}
	for _, skill := range skills {
		for _, resource := range array(field(skill, "resources")) {
			uri := text(field(resource, "uri"))
			content := read(uri)
			data := []byte(text(content["text"]))
			if blob, encoded := content["blob"]; encoded {
				data, _ = base64.StdEncoding.DecodeString(text(blob))
			}
			if "sha256:"+bytesHash(data) != field(resource, "digest") || int64(len(data)) != number(field(resource, "size")) {
				t.Fatalf("%s served %q, listed as %v", uri, data, resource)
			}
		}
	}
	for path, want := range map[string]Object{
		"SKILL.md":            {"mimeType": "text/markdown", "text": release["SKILL.md"]},
		"notes/bom.md":        {"mimeType": "text/markdown", "text": release["notes/bom.md"]},
		"notes/windows.txt":   {"mimeType": "text/plain", "text": release["notes/windows.txt"]},
		"assets/logo.png":     {"mimeType": "application/octet-stream", "blob": base64.StdEncoding.EncodeToString([]byte(release["assets/logo.png"]))},
		"references/guide.md": {"mimeType": "text/markdown", "text": release["references/guide.md"]},
		".gitkeep":            {"mimeType": "text/plain", "text": ""},
		"scripts/.gitkeep":    {"mimeType": "text/plain", "text": ""},
	} {
		content := read(root + path)
		delete(content, "uri")
		if !bytes.Equal(jsonBytes(content), jsonBytes(want)) {
			t.Fatalf("%s: %v, want %v", path, content, want)
		}
	}

	// skills/get answers for every skill the extension serves, listed or not.
	for _, skill := range skills {
		status, answer := f.modern(access, "skills/get", Object{"uri": field(skill, "uri")})
		if got := skillResult(t, status, answer)["skill"]; !bytes.Equal(jsonBytes(got), jsonBytes(skill)) {
			t.Fatalf("skills/get %v: %v", field(skill, "uri"), got)
		}
	}
	for _, over := range []struct {
		id, name string
		files    int
	}{{crowdedID, "crowded", len(crowded)}, {heavyID, "heavy", len(heavy)}} {
		uri := skillURI(f.project, over.id, over.name, "SKILL.md")
		status, answer := f.modern(access, "skills/get", Object{"uri": uri})
		if got := object(skillResult(t, status, answer)["skill"]); got["uri"] != uri || len(array(got["resources"])) != over.files {
			t.Fatalf("skills/get of %s: %v", over.name, got)
		}
	}
	read(skillURI(f.project, crowdedID, "crowded", "refs", "511.md"))

	// Anything else gets the same refusal, whether or not it exists.
	upper := "skill://" + strings.ToUpper(f.project) + strings.TrimPrefix(releaseURI, "skill://"+f.project)
	refused := []string{
		skillURI(f.project, releaseID, "other-name", "SKILL.md"),
		upper,
		skillURI(f.project, scripted, "scripted", "SKILL.md"),
		skillURI(f.project, executable, "executable", "SKILL.md"),
		skillURI(f.project, makefile, "makefile", "SKILL.md"),
		skillURI(f.project, emptyExecutable, "empty-executable", "SKILL.md"),
		skillURI(f.project, misnamed, "Release Check", "SKILL.md"),
		skillURI(f.project, plain, "plain", "SKILL.md"),
		skillURI(f.project, large, "large", "SKILL.md"),
		skillURI(f.project, plan, "plan-skill", "SKILL.md"),
		skillURI(f.otherProject, hidden, "hidden", "SKILL.md"),
		skillURI(ungranted, elsewhere, "elsewhere", "SKILL.md"),
		skillURI(f.project, deleted, "deleted", "SKILL.md"),
		skillURI(audiencePersonal, personal, "only-me", "SKILL.md"),
		skillURI(f.project, newID(), "release-check", "SKILL.md"),
		"https://example.test/SKILL.md",
		"skill://",
	}
	refused = append(refused, nonconforming...)
	// A file's URI names no skill.
	for _, uri := range append(refused, root+"references/guide.md") {
		status, answer := f.modern(access, "skills/get", Object{"uri": uri})
		failure := object(answer["error"])
		if status != http.StatusOK || number(failure["code"]) != -32602 || failure["message"] != "No skill is served at "+uri {
			t.Fatalf("skills/get %s: %d %v", uri, status, answer)
		}
	}
	status, answer = f.modern(access, "skills/get", nil)
	if failure := object(answer["error"]); status != http.StatusOK || number(failure["code"]) != -32602 {
		t.Fatalf("skills/get without a URI: %d %v", status, answer)
	}
	for _, uri := range append(refused, // and files and paths no served manifest has
		skillURI(f.project, scripted, "scripted", "scripts", "check.sh"),
		root+".DS_Store",
		root+"scripts/.DS_Store",
		root+"._SKILL.md",
		root+"__MACOSX/._SKILL.md",
		root+"references/Thumbs.db",
		skillURI(f.project, finderExecutable, "finder-executable", ".DS_Store"),
		root+"missing.md",
		root+"references/../SKILL.md",
		root+"%2e%2e/SKILL.md",
		root+"references%2Fguide.md",
		root+"references/r%c3%a9glages%20et%20notes.md",
		skillURI(f.project, releaseID, "other-name", "references", "guide.md"),
	) {
		status, answer := f.modern(access, "resources/read", Object{"uri": uri})
		failure := object(answer["error"])
		if status != http.StatusOK || number(failure["code"]) != -32602 || failure["message"] != "Resource not found" || field(failure["data"], "uri") != uri {
			t.Fatalf("resources/read %s: %d %v", uri, status, answer)
		}
	}

	// A new revision moves the skill to the top, and its manifest and reads
	// follow the new bytes, so a host holding the old digests sees a change.
	release["references/guide.md"] = "Read the revised guide.\n"
	f.saveTeamSkill(f.project, releaseID, 2, skillTime(80), release)
	status, answer = f.modern(access, "skills/list", nil)
	skills = array(skillResult(t, status, answer)["skills"])
	guide := root + "references/guide.md"
	var revised any
	for _, resource := range array(field(skills[0], "resources")) {
		if field(resource, "uri") == guide {
			revised = field(resource, "digest")
		}
	}
	if ids := listedSkillIDs(skills); !slices.Equal(ids, []string{releaseID, deployID, finderExecutable}) || revised != "sha256:"+bytesHash([]byte(release["references/guide.md"])) ||
		read(guide)["text"] != release["references/guide.md"] {
		t.Fatalf("after a new revision: %v", skills)
	}

	// A file whose bytes are gone is the server's failure, not the client's.
	lost := map[string]string{"SKILL.md": skillMD("lost-file", "Lost a file."), "notes.md": "Lost " + newID() + "\n"}
	lostID := f.saveTeamSkill(f.project, "", 1, skillTime(30), lost)
	if err := f.store.Blobs.Remove(f.project, bytesHash([]byte(lost["notes.md"]))); err != nil {
		t.Fatal(err)
	}
	status, answer = f.modern(access, "resources/read", Object{"uri": skillURI(f.project, lostID, "lost-file", "notes.md")})
	if failure := object(answer["error"]); status != http.StatusOK || number(failure["code"]) != -32603 || failure["message"] != "Internal error" {
		t.Fatalf("resources/read of a lost file: %d %v", status, answer)
	}
}

// skills/list has the newest 100 skills across the connection's projects,
// and skills/get serves the rest.
func TestHostedMCPSkillsListNewest(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.hostedMCP.skillsExtension = true
	access, _ := f.connect(f.alice, []string{"skills"}, []string{f.project, f.otherProject}, false, false)
	ids := []string{}
	for i := range 101 {
		project := f.project
		if i%2 == 1 {
			project = f.otherProject
		}
		ids = append(ids, f.saveTeamSkill(project, "", 1, skillTime(i), map[string]string{"SKILL.md": skillMD("one-of-many", "One of many skills.")}))
	}
	status, answer := f.modern(access, "skills/list", nil)
	newest := slices.Clone(ids[1:])
	slices.Reverse(newest)
	if got := listedSkillIDs(array(skillResult(t, status, answer)["skills"])); !slices.Equal(got, newest) {
		t.Fatalf("skills/list: %d skills, want the newest %d", len(got), len(newest))
	}
	oldest := skillURI(f.project, ids[0], "one-of-many", "SKILL.md")
	status, answer = f.modern(access, "skills/get", Object{"uri": oldest})
	if got := skillResult(t, status, answer)["skill"]; field(got, "uri") != oldest {
		t.Fatalf("skills/get of the 101st skill: %v", got)
	}
	// A cursor names a later page, and the list has none.
	status, answer = f.modern(access, "skills/list", Object{"cursor": "next"})
	if failure := object(answer["error"]); status != http.StatusOK || number(failure["code"]) != -32602 {
		t.Fatalf("skills/list with a cursor: %d %v", status, answer)
	}
}

// skills/list lists a skill at the extension's limits, 512 files or 16 MiB in
// all, and leaves out one over either. skills/get serves all four.
func TestHostedMCPSkillsListLimits(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.hostedMCP.skillsExtension = true
	access, _ := f.connect(f.alice, []string{"skills"}, []string{f.project}, false, false)
	withFiles := func(name string, count int) map[string]string {
		skill := map[string]string{"SKILL.md": skillMD(name, "At or over a limit.")}
		for i := range count - 1 {
			skill[fmt.Sprintf("refs/%03d.md", i)] = "ref\n"
		}
		return skill
	}
	withBytes := func(name string, total int) map[string]string {
		skill := map[string]string{"SKILL.md": skillMD(name, "At or over a limit.")}
		for i, rest := 0, total-len(skill["SKILL.md"]); rest > 0; i++ {
			skill[fmt.Sprintf("data/%02d.txt", i)] = strings.Repeat("y", min(rest, 1_000_000))
			rest -= 1_000_000
		}
		return skill
	}
	// The skills at a limit also hold operating-system metadata, which no
	// limit counts, since the extension doesn't serve it: not even the
	// 1,000,000 bytes the extension allows any file it serves.
	filesAtLimit, bytesAtLimit := withFiles("files-at-limit", 512), withBytes("bytes-at-limit", 16_777_216)
	filesAtLimit[".DS_Store"] = finderMetadataFile + strings.Repeat("\x00", 1_000_001-len(finderMetadataFile))
	filesAtLimit["__MACOSX/._SKILL.md"] = "AppleDouble"
	bytesAtLimit[".DS_Store"] = finderMetadataFile
	skills := []struct {
		name  string
		files map[string]string
	}{
		{"files-at-limit", filesAtLimit},
		{"files-over-limit", withFiles("files-over-limit", 513)},
		{"bytes-at-limit", bytesAtLimit},
		{"bytes-over-limit", withBytes("bytes-over-limit", 16_777_217)},
	}
	ids := map[string]string{}
	for i, skill := range skills {
		ids[skill.name] = f.saveTeamSkill(f.project, "", 1, skillTime(i), skill.files)
	}
	status, answer := f.modern(access, "skills/list", nil)
	if got := listedSkillIDs(array(skillResult(t, status, answer)["skills"])); !slices.Equal(got, []string{ids["bytes-at-limit"], ids["files-at-limit"]}) {
		t.Fatalf("skills/list: %v", got)
	}
	for _, skill := range skills {
		uri := skillURI(f.project, ids[skill.name], skill.name, "SKILL.md")
		status, answer := f.modern(access, "skills/get", Object{"uri": uri})
		served := len(skill.files)
		for _, path := range []string{".DS_Store", "__MACOSX/._SKILL.md"} {
			if _, metadata := skill.files[path]; metadata {
				served--
			}
		}
		if got := skillResult(t, status, answer)["skill"]; field(got, "uri") != uri || len(array(field(got, "resources"))) != served {
			t.Fatalf("skills/get of %s: %v", skill.name, got)
		}
	}
}

// One skills/list reads at most 16 MiB of SKILL.md files, newest first, by
// the sizes in their manifests. It stops before the file that would take it
// past that, and skills/get still serves the skills it didn't reach.
func TestHostedMCPSkillsListReadLimit(t *testing.T) {
	large := slices.Repeat([]int{1_000_000}, 16)
	rest := hostedMCPSkillListReadLimit - 16*1_000_000
	for _, test := range []struct {
		name string
		// The sizes of the SKILL.md files, newest first. 0 leaves one small.
		sizes  []int
		listed int
	}{
		// Seventeen files come to exactly the limit, and an eighteenth,
		// however small, goes past it.
		{"at the limit", append(slices.Clone(large), rest, 0), 17},
		// The list stops at the file that goes past the limit, though a
		// smaller, older one would still fit.
		{"past the limit", append(slices.Clone(large), 1_000_000, rest), 16},
	} {
		t.Run(test.name, func(t *testing.T) {
			f := newCLIFixture(t, "cloud")
			f.api.Settings.hostedMCP.skillsExtension = true
			access, _ := f.connect(f.alice, []string{"skills"}, []string{f.project}, false, false)
			ids, names := []string{}, []string{}
			for i, size := range test.sizes {
				name := fmt.Sprintf("large-%02d", i)
				markdown := skillMD(name, "Has a large SKILL.md.")
				if size > 0 {
					markdown += strings.Repeat("x", size-len(markdown))
				}
				ids = append(ids, f.saveTeamSkill(f.project, "", 1, skillTime(100-i), map[string]string{"SKILL.md": markdown}))
				names = append(names, name)
			}
			// The second call finds the frontmatter it read cached, and gives
			// the same answer: the limit counts the files, not cache misses.
			for range 2 {
				status, answer := f.modern(access, "skills/list", nil)
				if got := listedSkillIDs(array(skillResult(t, status, answer)["skills"])); !slices.Equal(got, ids[:test.listed]) {
					t.Fatalf("skills/list: %v, want %v", got, ids[:test.listed])
				}
			}
			for i := test.listed; i < len(ids); i++ {
				uri := skillURI(f.project, ids[i], names[i], "SKILL.md")
				status, answer := f.modern(access, "skills/get", Object{"uri": uri})
				if got := skillResult(t, status, answer)["skill"]; field(got, "uri") != uri {
					t.Fatalf("skills/get %s: %v", names[i], got)
				}
			}
		})
	}
}

// gatedBlobs records each blob read, and holds the first read of one blob
// until released.
type gatedBlobs struct {
	BlobStore
	hold          string
	held, release chan struct{}
	once          sync.Once
	mu            sync.Mutex
	reads         []string
}

func (b *gatedBlobs) Read(project, hash string) ([]byte, error) {
	b.mu.Lock()
	b.reads = append(b.reads, hash)
	b.mu.Unlock()
	if hash == b.hold {
		b.once.Do(func() {
			close(b.held)
			<-b.release
		})
	}
	return b.BlobStore.Read(project, hash)
}

// skills/list reads no file of a skill it can't list, and reads the others
// only once it holds no project lock, so it never holds up a push. skills/get
// reads no file of a skill with a script.
func TestHostedMCPSkillsListReadsFilesLast(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.hostedMCP.skillsExtension = true
	access, _ := f.connect(f.alice, []string{"skills"}, []string{f.project}, false, false)
	// Each SKILL.md is new, so no earlier listing has read it.
	served := skillMD("served", "Served "+newID()+".")
	scripted := skillMD("scripted", "Runs a check "+newID()+".")
	crowded := map[string]string{"SKILL.md": skillMD("crowded", "Has 513 files "+newID()+".")}
	for i := range 512 {
		crowded[fmt.Sprintf("notes/%d.md", i)] = "A note.\n"
	}
	id := f.saveTeamSkill(f.project, "", 1, skillTime(1), map[string]string{"SKILL.md": served})
	scriptedID := f.saveTeamSkill(f.project, "", 1, skillTime(2), map[string]string{"SKILL.md": scripted, "scripts/check.sh": "#!/bin/sh\nmake check\n"})
	f.saveTeamSkill(f.project, "", 1, skillTime(3), crowded)
	blobs := &gatedBlobs{BlobStore: f.store.Blobs, hold: bytesHash([]byte(served)), held: make(chan struct{}), release: make(chan struct{})}
	f.store.Blobs = blobs
	release := sync.OnceFunc(func() { close(blobs.release) })
	t.Cleanup(release)
	listed := make(chan *httptest.ResponseRecorder, 1)
	go func() { listed <- f.mcp(modernHeaders(access, "skills/list", ""), modernBody("skills/list", nil)) }()
	select {
	case <-blobs.held:
	case <-time.After(30 * time.Second):
		t.Fatal("skills/list didn't read the served skill's SKILL.md")
	}
	// A push locks the project while skills/list reads the file.
	tx, err := f.store.Pool.Begin(t.Context())
	if err != nil {
		t.Fatal(err)
	}
	_, locked := tx.Exec(t.Context(), "select id from orka.projects where id=$1 for update nowait", f.project)
	_ = tx.Rollback(context.Background())
	release()
	rec := <-listed
	if locked != nil {
		t.Fatalf("a push waits for skills/list: %v", locked)
	}
	if got := listedSkillIDs(array(skillResult(t, rec.Code, answerOf(t, rec))["skills"])); !slices.Equal(got, []string{id}) {
		t.Fatalf("skills/list: %v", got)
	}
	status, answer := f.modern(access, "skills/get", Object{"uri": skillURI(f.project, scriptedID, "scripted", "SKILL.md")})
	if failure := object(answer["error"]); status != http.StatusOK || number(failure["code"]) != -32602 {
		t.Fatalf("skills/get of a skill with a script: %d %v", status, answer)
	}
	blobs.mu.Lock()
	defer blobs.mu.Unlock()
	for _, unlisted := range []string{scripted, crowded["SKILL.md"]} {
		if slices.Contains(blobs.reads, bytesHash([]byte(unlisted))) {
			t.Fatalf("read a SKILL.md it can't serve: %q", unlisted)
		}
	}
}

// skills/list looks at no more than the newest 1,000 skills of the
// connection's projects, served or not, and skills/get serves the rest.
func TestHostedMCPSkillsListScanBound(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.hostedMCP.skillsExtension = true
	access, _ := f.connect(f.alice, []string{"skills"}, []string{f.project}, false, false)
	id := f.saveTeamSkill(f.project, "", 1, skillTime(1), map[string]string{"SKILL.md": skillMD("oldest", "The oldest skill.")})
	files := []Object{}
	for _, file := range []struct{ path, content string }{{"SKILL.md", skillMD("scripted", "Runs a check.")}, {"scripts/check.sh", "#!/bin/sh\nmake check\n"}} {
		hash, err := f.store.Blobs.Put(f.project, []byte(file.content))
		if err != nil {
			t.Fatal(err)
		}
		files = append(files, Object{"path": file.path, "hash": hash, "size": len(file.content), "executable": false})
	}
	scanned := 1
	for _, newer := range []int{999, 1} {
		f.exec(`insert into orka.resources select $1::uuid,id,1,jsonb_build_object('kind','skill','resourceId',id::text,'projectId',$1::text,
			'deleted',false,'owner',$2::text,'source','shared','logicalPath',id::text,'title','Scripted skill','revision',1,'updatedAt',$3::text,
			'files',$4::jsonb) from (select gen_random_uuid() as id from generate_series(1,$5::int)) skills`,
			f.project, f.alice, skillTime(2), string(jsonBytes(files)), newer)
		scanned += newer
		want := []string{}
		if scanned <= 1_000 {
			want = []string{id}
		}
		status, answer := f.modern(access, "skills/list", nil)
		if got := listedSkillIDs(array(skillResult(t, status, answer)["skills"])); !slices.Equal(got, want) {
			t.Fatalf("skills/list of %d skills: %v", scanned, got)
		}
	}
	uri := skillURI(f.project, id, "oldest", "SKILL.md")
	status, answer := f.modern(access, "skills/get", Object{"uri": uri})
	if got := skillResult(t, status, answer)["skill"]; field(got, "uri") != uri {
		t.Fatalf("skills/get of a skill behind 1,000 newer ones: %v", got)
	}
}
