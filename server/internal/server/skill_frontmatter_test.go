package server

import (
	"encoding/json"
	"reflect"
	"strings"
	"testing"
)

func frontmatterFields(t *testing.T, frontmatter skillFrontmatter) any {
	t.Helper()
	if frontmatter.JSON == nil {
		return nil
	}
	var fields any
	if err := json.Unmarshal(frontmatter.JSON, &fields); err != nil {
		t.Fatalf("frontmatter isn't JSON: %s", frontmatter.JSON)
	}
	return fields
}

// The whole frontmatter reaches the manifest as JSON, nested values included.
func TestSkillFrontmatterRendersEveryField(t *testing.T) {
	markdown := "\ufeff---\r\n" + `name: release-check
description: >
  Checks a release
  before it ships.
license: "Apache-2.0"
allowed-tools:
  - Bash(git:*)
  - Read
metadata:
  owner: platform
settings:
  tags: [release, "ci"]
  nested:
    level: 2
    enabled: true
    ratio: 0.5
    none: null
    when: 2026-12-10
    script: |
      set -e
      make check
'quoted key': 'it''s'
---
# Release check

Run the checks.
`
	frontmatter := parseSkillFrontmatter([]byte(markdown))
	want := map[string]any{
		"name": "release-check", "description": "Checks a release before it ships.\n", "license": "Apache-2.0",
		"allowed-tools": []any{"Bash(git:*)", "Read"}, "metadata": map[string]any{"owner": "platform"},
		"settings": map[string]any{"tags": []any{"release", "ci"}, "nested": map[string]any{
			"level": float64(2), "enabled": true, "ratio": 0.5, "none": nil, "when": "2026-12-10", "script": "set -e\nmake check\n"}},
		"quoted key": "it's",
	}
	if got := frontmatterFields(t, frontmatter); !reflect.DeepEqual(got, want) {
		t.Fatalf("frontmatter %s, want %v", frontmatter.JSON, want)
	}
	if !frontmatter.Servable || frontmatter.Name != "release-check" {
		t.Fatalf("a valid skill can't be served: %+v", frontmatter)
	}
	// HTML-sensitive characters stay as written.
	if tagged := parseSkillFrontmatter([]byte("---\nname: tags\ndescription: Use <b> & <i>\n---\n")); !strings.Contains(string(tagged.JSON), "Use <b> & <i>") {
		t.Fatalf("frontmatter was escaped: %s", tagged.JSON)
	}
}

// Plain scalars read with the YAML 1.2 core schema, as the MCP SDK reads
// them: only its spellings of null, booleans and numbers have a type, and
// every other plain scalar is a string.
func TestSkillFrontmatterReadsYAML12Scalars(t *testing.T) {
	head := "---\nname: fixture\ndescription: A fixture skill.\n"
	// The JSON text pins a number, where a float64 decoded from it couldn't
	// tell 9007199254740993 from 9007199254740992.
	frontmatterWith := func(value any) string {
		data, _ := json.Marshal(Object{"name": "fixture", "description": "A fixture skill.", "value": value})
		return string(data)
	}
	for plain, want := range map[string]any{
		"0b101": "0b101", "-0b101": "-0b101", "1_000": "1_000", "010": float64(10), "0777": float64(777), "0o17": float64(15), "-0o17": "-0o17",
		"0x1F": float64(31), "0X1F": "0X1F", "+0x1F": "+0x1F", "+12": float64(12), "-0.5": -0.5, ".5": 0.5, "5.": float64(5), "1e3": float64(1000),
		"1E-2": 0.01, "9007199254740993": float64(9007199254740992), "yes": "yes", "No": "No", "on": "on", "y": "y", "True": true, "FALSE": false,
		"tRUE": "tRUE", "~": nil, "Null": nil, "nULL": "nULL", "": nil, "2026-12-10": "2026-12-10", "12:30:00": "12:30:00", "0.1.2": "0.1.2",
	} {
		frontmatter := parseSkillFrontmatter([]byte(head + "value: " + plain + "\n---\n"))
		if string(frontmatter.JSON) != frontmatterWith(want) {
			t.Errorf("%q read as %s, want %s", plain, frontmatter.JSON, frontmatterWith(want))
		}
		quoted := parseSkillFrontmatter([]byte(head + "value: '" + plain + "'\n---\n"))
		if fields, _ := frontmatterFields(t, quoted).(map[string]any); fields["value"] != plain {
			t.Errorf("quoted %q read as %#v", plain, fields["value"])
		}
	}
	// A tagged scalar must read as its tag's type, and a tagged collection
	// may only be a mapping tagged !!map or a sequence tagged !!seq. yaml.v3
	// ignores a bare !. The SDK's reader refuses every tag, so none of these
	// gets a uri.
	for tagged, want := range map[string]any{
		"! 010": float64(10), "! 0b101": "0b101", "! {a: 1}": map[string]any{"a": float64(1)}, "! [a]": []any{"a"},
		"!!int 010": float64(10), "!!int 0x1F": float64(31), "!!float 1": float64(1), "!!float .5": 0.5, "!!bool True": true, "!!null ~": nil,
		"!!str 010": "010", "!!int 0b101": "malformed", "!!int 1.5": "malformed", "!!bool yes": "malformed", "!!null 0": "malformed", "!!float x": "malformed",
		"!!map {a: 1}": map[string]any{"a": float64(1)}, "!!map\n  a: 1": map[string]any{"a": float64(1)}, "!!seq [a]": []any{"a"}, "!!seq\n  - a": []any{"a"},
		"!!set {a, b}": "malformed", "!!set\n  ? a": "malformed", "!!omap [{a: 1}]": "malformed", "!!omap\n  - a: 1": "malformed", "!!pairs [{a: 1}]": "malformed",
		"!custom {a: 1}": "malformed", "!custom [a]": "malformed", "!!map [a]": "malformed", "!!seq {a: 1}": "malformed", "[!!set {a}]": "malformed",
	} {
		frontmatter := parseSkillFrontmatter([]byte(head + "value: " + tagged + "\n---\n"))
		fields, rendered := frontmatterFields(t, frontmatter).(map[string]any)
		if got := fields["value"]; want == "malformed" && rendered || want != "malformed" && !reflect.DeepEqual(got, want) {
			t.Errorf("%q read as %s", tagged, frontmatter.JSON)
		}
		if frontmatter.Servable {
			t.Errorf("%q is servable", tagged)
		}
	}
	// A key must read as a string.
	for key, valid := range map[string]bool{"0b101": true, "2026-12-10": true, "yes": true, "010": false, "0x1F": false, "null": false} {
		frontmatter := parseSkillFrontmatter([]byte(head + key + ": value\n---\n"))
		if fields, _ := frontmatterFields(t, frontmatter).(map[string]any); (fields[key] == "value") != valid {
			t.Errorf("key %q: %s", key, frontmatter.JSON)
		}
	}
}

// A malformed or oversized frontmatter leaves the entry without frontmatter,
// rather than failing the list.
func TestSkillFrontmatterRefusesMalformedInput(t *testing.T) {
	valid := "name: fixture\ndescription: A fixture skill.\n"
	for name, markdown := range map[string]string{
		"no frontmatter":       "# Fixture\n",
		"not closed":           "---\n" + valid + "# Fixture\n",
		"only an opening line": "---",
		"empty":                "---\n---\n# Fixture\n",
		"a list":               "---\n- name\n- description\n---\n",
		"a scalar":             "---\nfixture\n---\n",
		"invalid YAML":         "---\nname: [fixture\ndescription: A fixture skill.\n---\n",
		"an anchor":            "---\n" + valid + "base: &base {a: 1}\n---\n",
		"an alias":             "---\n" + valid + "copy: *base\n---\n",
		"an alias bomb":        "---\n" + valid + "a: &a [x, x]\nb: &b [*a, *a]\nc: [*b, *b]\n---\n",
		"a merge key":          "---\n" + valid + "<<: {extra: 1}\n---\n",
		"a number key":         "---\n" + valid + "1: one\n---\n",
		"a boolean key":        "---\n" + valid + "true: yes\n---\n",
		"a null key":           "---\n" + valid + "~: nothing\n---\n",
		"a mapping key":        "---\n" + valid + "? {a: 1}\n: value\n---\n",
		"a repeated key":       "---\n" + valid + "name: other\n---\n",
		"a custom tag":         "---\n" + valid + "extra: !custom value\n---\n",
		"a binary value":       "---\n" + valid + "icon: !!binary aGVsbG8=\n---\n",
		// yaml.v3 refuses an escaped surrogate, even one of a pair the SDK
		// reads as a character.
		"an escaped surrogate pair": "---\n" + valid + "emoji: \"\\uD83D\\uDE00\"\n---\n",
		"an escaped lone surrogate": "---\n" + valid + "emoji: \"\\U0000D83D\"\n---\n",
		"infinity":                  "---\n" + valid + "limit: .inf\n---\n",
		"not a number":              "---\n" + valid + "limit: .nan\n---\n",
		"too large for JSON":        "---\n" + valid + "limit: 1e999\n---\n",
		"a second document":         "---\n" + valid + "...\nextra: 1\n---\n",
		"invalid UTF-8":             "---\n" + valid + "extra: \xff\n---\n",
		"too deep":                  "---\n" + valid + "deep: " + strings.Repeat("[", 40) + strings.Repeat("]", 40) + "\n---\n",
		"too large":                 "---\n" + valid + "padding: " + strings.Repeat("x", skillFrontmatterLimit) + "\n---\n",
		// A SKILL.md that get_skill_file doesn't serve as text has none.
		"a NUL in the body":           "---\n" + valid + "---\n# Fixture\x00\n",
		"invalid UTF-8 in the body":   "---\n" + valid + "---\n# Fixture \xff\n",
		"a file over 1,000,000 bytes": "---\n" + valid + "---\n" + strings.Repeat("x", 1_000_000),
	} {
		if frontmatter := parseSkillFrontmatter([]byte(markdown)); frontmatter.JSON != nil || frontmatter.Servable {
			t.Errorf("%s: rendered %s", name, frontmatter.JSON)
		}
	}
	// Right up to the limit is still read.
	padding := skillFrontmatterLimit - len(valid) - len("padding: \n")
	if frontmatter := parseSkillFrontmatter([]byte("---\n" + valid + "padding: " + strings.Repeat("x", padding) + "\n---\n")); !frontmatter.Servable {
		t.Fatal("frontmatter at the limit was refused")
	}
	head := "---\n" + valid + "---\n"
	if frontmatter := parseSkillFrontmatter([]byte(head + strings.Repeat("x", 1_000_000-len(head)))); !frontmatter.Servable {
		t.Fatal("a SKILL.md of 1,000,000 bytes was refused")
	}
}

// A skill has a URI only when its frontmatter follows the Agent Skills rules
// the MCP SDK checks of every skill entry. Its frontmatter is still listed.
func TestSkillFrontmatterEntryRules(t *testing.T) {
	for name, want := range map[string]bool{
		"a": true, "release-check": true, "v2-checks-9": true, strings.Repeat("a", 64): true,
		"": false, strings.Repeat("a", 65): false, "-release": false, "release-": false, "release--check": false,
		"Release-check": false, "release_check": false, "release check": false, "réléase": false, "release/check": false,
	} {
		if validSkillName(name) != want {
			t.Errorf("name %q valid = %t", name, !want)
		}
	}
	servable := func(frontmatter string) skillFrontmatter {
		t.Helper()
		parsed := parseSkillFrontmatter([]byte("---\n" + frontmatter + "\n---\n"))
		if parsed.JSON == nil {
			t.Fatalf("frontmatter %q didn't parse", frontmatter)
		}
		return parsed
	}
	astral := strings.Repeat("😀", 512) // 1,024 UTF-16 units
	valid := "name: fixture\ndescription: A fixture skill.\n"
	for frontmatter, want := range map[string]bool{
		"name: fixture\ndescription: x":                                      true,
		"name: fixture\ndescription: " + strings.Repeat("d", 1024):           true,
		"name: fixture\ndescription: " + astral:                              true,
		"name: fixture\ndescription: " + astral + "d":                        false,
		"name: fixture\ndescription: " + strings.Repeat("d", 1025):           false,
		"name: fixture\ndescription: ''":                                     false,
		"name: fixture":                                                      false,
		"description: A fixture skill.":                                      false,
		"name: Fixture Skill\ndescription: A fixture skill.":                 false,
		"name: 2026\ndescription: A fixture skill.":                          false,
		"name: fixture\ndescription: 12":                                     false,
		"name: fixture\ndescription: [a, b]":                                 false,
		"name: \"fixture\"\ndescription: \"A fixture skill.\"\nversion: 1.0": true,
		// compatibility, when present, is a string of 1 to 500 characters,
		// counted as UTF-16 code units like the description.
		valid + "compatibility: Needs git and network access":     true,
		valid + "compatibility: " + strings.Repeat("c", 500):      true,
		valid + "compatibility: " + astral[:4*250]:                true,
		valid + "compatibility: " + astral[:4*250] + "c":          false,
		valid + "compatibility: " + strings.Repeat("c", 501):      false,
		valid + "compatibility: ''":                               false,
		valid + "compatibility:":                                  false,
		valid + "compatibility: 12":                               false,
		valid + "compatibility: [git]":                            false,
		valid + "metadata: {owner: platform, version: '1.0'}":     true,
		valid + "metadata: {}":                                    true,
		valid + "metadata: {version: 1.0}":                        false,
		valid + "metadata: {owner: [a, b]}":                       false,
		valid + "metadata: {owner: {team: platform}}":             false,
		valid + "metadata: {owner: null}":                         false,
		valid + "metadata: {enabled: true}":                       false,
		valid + "metadata:":                                       false,
		valid + "metadata: platform":                              false,
		valid + "metadata: [owner, platform]":                     false,
		valid + "license: Apache-2.0\nallowed-tools: Bash(git:*)": true,
	} {
		if parsed := servable(frontmatter); parsed.Servable != want {
			t.Errorf("%q servable = %t", frontmatter, parsed.Servable)
		}
	}
}

// One rule makes a skill file a script, for thencee and the MCP skills
// extension to match: anything but a clearly inert document is one.
func TestSkillScriptRule(t *testing.T) {
	for path, want := range map[string]bool{
		"SKILL.md": false, "references/guide.md": false, "notes/scripts/x.md": false, "script.md": false, "README.markdown": false,
		"notes.txt": false, "data/table.CSV": false, "config.json": false, "config.yaml": false, "config.yml": false, "pyproject.toml": false,
		"assets/logo.png": false, "assets/photo.JPG": false, "assets/photo.jpeg": false, "assets/loop.gif": false, "assets/hero.webp": false,
		"guide.pdf":        false,
		"scripts/check.sh": true, "scripts/README.md": true, "Scripts/notes.txt": true, "scripts/nested/data.json": true,
		"tools/run.py": true, "bin/deploy.SH": true, "build.ps1": true, "lib/index.mjs": true, "lib/index.ts": true,
		"tools/setup.bat": true, "tools/setup.CMD": true, "Release.command": true, "tool.exe": true, "scripts": true,
		"Makefile": true, ".bashrc": true, "LICENSE": true, "main.go": true, "lib/tool.jar": true, "Dockerfile": true, "assets/logo.svg": true,
		"page.html": true, "notes.mdx": true, "archive.tar.gz": true, "data.xml": true, "assets/logo.bin": true, "notes.": true,
		// Names that only resemble operating-system metadata, which the
		// callers leave out first, follow the rule too.
		".ds_store": true, ".DS_STORE": true, "notes.DS_Store": true, "_run.sh": true,
	} {
		if skillScript(path, 1, false) != want {
			t.Errorf("%s is a script: %t", path, !want)
		}
	}
	for _, path := range []string{"bin/release", "SKILL.md", "scripts/README.md"} {
		if !skillScript(path, 1, true) {
			t.Errorf("an executable %s isn't a script", path)
		}
	}
	// An empty file can't run anything, so it isn't a script, whatever its
	// name or folder, unless it is marked executable.
	for _, path := range []string{".gitkeep", "scripts/.gitkeep", "scripts/check.sh", "Makefile", "lib/__init__.py", ".ds_store", "notes.txt"} {
		if skillScript(path, 0, false) {
			t.Errorf("an empty %s is a script", path)
		}
		if !skillScript(path, 0, true) {
			t.Errorf("an empty, executable %s isn't a script", path)
		}
	}
}

// A skill's URI names it by project and resource, or as personal by item, so
// two skills with one name never share a URI.
func TestSkillURIs(t *testing.T) {
	project, first, second, item := newID(), newID(), newID(), newID()
	frontmatter := parseSkillFrontmatter([]byte("---\nname: release-check\ndescription: Checks a release.\n---\n"))
	uris := map[string]bool{}
	for _, owner := range [][2]string{{project, first}, {project, second}, {audiencePersonal, item}} {
		listed := Object{}
		describeSkill(listed, []Object{{"path": "SKILL.md", "hash": "abc", "size": 1, "executable": false}}, frontmatter, owner[0], owner[1])
		uri := text(listed["uri"])
		if uri != "skill://"+owner[0]+"/"+owner[1]+"/release-check/SKILL.md" || uris[uri] {
			t.Fatalf("skill URI %q", uri)
		}
		uris[uri] = true
		files := array(listed["files"])
		if len(files) != 1 || field(files[0], "sha256") != "abc" || field(files[0], "script") != false || field(files[0], "hash") != "abc" {
			t.Fatalf("manifest %v", files)
		}
	}
	if got := skillURI("a b", "c/d", "SKILL.md"); got != "skill://a%20b/c%2Fd/SKILL.md" {
		t.Fatalf("segments weren't percent-encoded: %s", got)
	}
	unnamed := Object{}
	describeSkill(unnamed, nil, parseSkillFrontmatter([]byte("---\nname: Release Check\ndescription: Checks a release.\n---\n")), project, first)
	if unnamed["uri"] != nil || unnamed["frontmatter"] == nil {
		t.Fatalf("an invalid name must drop the URI and keep the frontmatter: %v", unnamed)
	}
	malformed := Object{}
	describeSkill(malformed, nil, parseSkillFrontmatter([]byte("---\nname: [broken\n---\n")), project, first)
	if malformed["uri"] != nil || malformed["frontmatter"] != nil || malformed["files"] == nil {
		t.Fatalf("a malformed frontmatter must leave the entry without frontmatter and URI: %v", malformed)
	}
}

// The cache keys parsed frontmatter by the SKILL.md hash and skips failed
// reads.
func TestSkillFrontmatterCache(t *testing.T) {
	hash := bytesHash([]byte(newID()))
	reads := 0
	read := func() ([]byte, bool) {
		reads++
		return []byte("---\nname: cached\ndescription: Cached once.\n---\n"), true
	}
	for range 3 {
		if frontmatter := cachedSkillFrontmatter(hash, read); frontmatter.Name != "cached" || !frontmatter.Servable {
			t.Fatalf("cached frontmatter %+v", frontmatter)
		}
	}
	if reads != 1 {
		t.Fatalf("read SKILL.md %d times", reads)
	}
	failed := bytesHash([]byte(newID()))
	if frontmatter := cachedSkillFrontmatter(failed, func() ([]byte, bool) { return nil, false }); frontmatter.JSON != nil {
		t.Fatalf("a failed read returned frontmatter: %+v", frontmatter)
	}
	if frontmatter := cachedSkillFrontmatter(failed, read); frontmatter.Name != "cached" {
		t.Fatalf("a failed read was cached: %+v", frontmatter)
	}
}
