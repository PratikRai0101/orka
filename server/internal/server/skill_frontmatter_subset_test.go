package server

import (
	"encoding/json"
	"reflect"
	"strings"
	"testing"
)

// readFrontmatterSubset reads a SKILL.md as the MCP SDK's frontmatter reader
// does. The TypeScript SDK 2.4.0 read each of these files as shown, or
// refused it where the wanted JSON is empty.
func TestSkillFrontmatterSubset(t *testing.T) {
	for markdown, want := range map[string]string{
		"---\nname: release-check\ndescription: >\n  Checks a release\n  before it ships.\n\n  Then tags it.\nnotes: |\n  one\n    two\n\n  three\nkept: |+\n  a\n\nstripped: >-\n  a\n   b\n  c\n---\n# Body\n": `{"name":"release-check",
			"description":"Checks a release before it ships.\nThen tags it.\n","notes":"one\n  two\n\nthree\n","kept":"a\n\n","stripped":"a\n b\nc"}`,
		"---\nname: x\nplain: a\n  continued\n\n  after a blank\nlist:\n- a\n- b: 1\n  c: 2\n- - d\n  - e\nflow: {a: [1, {b: 'it''s'}], \"c\": \"\\x41\\u00e9\\U0001F600\\t\"}\nempty:\nnone: ~ # comment\n---\n": `{"name":"x",
			"plain":"a continued\nafter a blank","list":["a",{"b":1,"c":2},["d","e"]],"flow":{"a":[1,{"b":"it's"}],"c":"Aé😀\t"},"empty":null,"none":null}`,
		"---\r\n# comment\r\nkey: value\r\n---\r\n": `{"key":"value"}`,
		"\ufeff---\nkey: value\n---  \nbody\n":      `{"key":"value"}`,
		"---\n---\n":                                `{}`,
		"---\nkey: [?a]\n---\n":                     `{"key":["?a"]}`,
		"---\nkey: value\u2028---\n":                `{"key":"value\u2028"}`,
		"---\nkey: value\n":                         "",
		"--- \nkey: value\n---\n":                   "",
		"---\nkey: \"multi\n  line\"\n---\n":        "",
		"---\nkey: [a,\n  b]\n---\n":                "",
		"---\nkey: |2\n  text\n---\n":               "",
		"---\nkey: a # comment\n  continued\n---\n": "",
		"---\nkey: a: b\n---\n":                     "",
		"---\nkey: [a: b]\n---\n":                   "",
		"---\nkey: [a, , b]\n---\n":                 "",
		"---\nkey: &anchor value\n---\n":            "",
		"---\nkey: !tag value\n---\n":               "",
		"---\n__proto__: value\n---\n":              "",
		"---\nouter:\n  __proto__: value\n---\n":    "",
		"---\n? key\n: value\n---\n":                "",
		"---\n010: value\n---\n":                    "",
		"---\nkey: value\n\tother: value\n---\n":    "",
		"---\nkey: value\nkey: again\n---\n":        "",
		"---\n- a\n- b\n---\n":                      "",
		"---\nkey: .inf\n---\n":                     "",
		"---\nkey: \"\\q\"\n---\n":                  "",
		"---\nkey: value\n  more: indented\n---\n":  "",
		"---\n\ufeffkey: value\n---\n":              "",
		"---\nkey: `value`\n---\n":                  "",
		"---\nkey: " + strings.Repeat("[", 33) + strings.Repeat("]", 33) + "\n---\n": "",
		// The SDK reads these with a lone UTF-16 surrogate, which JSON from Go
		// can't carry, so the port refuses them.
		"---\nkey: \"\\ud800\"\n---\n":               "",
		"---\nkey: \"\\uDE00\"\n---\n":               "",
		"---\nkey: \"\\uDE00\\uD83D\"\n---\n":        "",
		"---\nkey: \"\\uD83D\\u0041\"\n---\n":        "",
		"---\nkey: \"\\uD83Dx\"\n---\n":              "",
		"---\nkey: \"\\uD83D\\uD83D\\uDE00\"\n---\n": "",
		// An escaped high surrogate followed at once by an escaped low one
		// reads as the pair's character.
		"---\nkey: \"a\\uD83D\\uDE00b\"\n---\n":     `{"key":"a😀b"}`,
		"---\nkey: \"\\U0000D83D\\uDE00\"\n---\n":   `{"key":"😀"}`,
		"---\nkey: [\"\\uD83D\\U0000DE00\"]\n---\n": `{"key":["😀"]}`,
		"---\n\"\\uD83D\\uDE00\": value\n---\n":     `{"😀":"value"}`,
	} {
		fields, err := readFrontmatterSubset(markdown)
		if want == "" {
			if err == nil {
				t.Errorf("%q read as %v, want a refusal", markdown, fields)
			}
			continue
		}
		var wanted Object
		if err := json.Unmarshal([]byte(want), &wanted); err != nil {
			t.Fatal(err)
		}
		if err != nil || !reflect.DeepEqual(fields, wanted) {
			t.Errorf("%q read as %v (%v), want %s", markdown, fields, err, want)
		}
	}
}

// A skill is served only when the SDK's reader reads its frontmatter as
// list_skills does, since a host checks the SKILL.md with that reader. The
// frontmatter is still listed.
func TestSkillFrontmatterServedOnlyAsTheSDKReadsIt(t *testing.T) {
	valid := "name: fixture\ndescription: A fixture skill.\n"
	for name, markdown := range map[string]string{
		"a multi-line quoted value":     "---\n" + valid + "notes: \"multi\n  line\"\n---\n",
		"a multi-line flow collection":  "---\n" + valid + "allowed-tools: [Read,\n  Write]\n---\n",
		"an indentation indicator":      "---\n" + valid + "notes: |2\n  text\n---\n",
		"a __proto__ key":               "---\n" + valid + "__proto__: value\n---\n",
		"a nested __proto__ key":        "---\n" + valid + "settings:\n  __proto__: value\n---\n",
		"a mapping in a flow sequence":  "---\n" + valid + "allowed-tools: [Read: all]\n---\n",
		"a value read differently":      "---\n" + valid + "allowed-tools: [?a]\n---\n",
		"an opening line with a space":  "--- \n" + valid + "---\n",
		"a description over two quotes": "---\nname: fixture\ndescription: 'A fixture\n  skill.'\n---\n",
	} {
		frontmatter := parseSkillFrontmatter([]byte(markdown))
		if frontmatter.JSON == nil || frontmatter.Servable {
			t.Errorf("%s: %+v", name, frontmatter)
		}
	}
	// Nor is a team skill whose SKILL.md starts with two byte order marks:
	// the SDK takes off one, then finds no --- line.
	reader, resource, _ := storedSkill(t, "\xef\xbb\xbf\xef\xbb\xbf---\n"+valid+"---\n")
	if frontmatter := reader.teamSkillFrontmatter(&Queries{}, resource); frontmatter.JSON != nil || frontmatter.Servable {
		t.Errorf("two byte order marks: %+v", frontmatter)
	}
}

// A team skill and an Only me skill with the same SKILL.md share a cache
// entry, so both paths read the bytes as stored, and the entry is the same
// whichever reads them first.
func TestSkillFrontmatterReadAlikeOnBothPaths(t *testing.T) {
	valid := "---\nname: fixture\ndescription: A fixture skill.\n---\n"
	for _, markdown := range []string{valid, "\xef\xbb\xbf" + valid, "\xef\xbb\xbf\xef\xbb\xbf" + valid} {
		reader, team, hash := storedSkill(t, markdown)
		onlyMe := Object{"files": []any{Object{"path": "SKILL.md", "content": markdown}}}
		forgetSkillFrontmatter(hash)
		teamFirst := reader.teamSkillFrontmatter(&Queries{}, team)
		forgetSkillFrontmatter(hash)
		onlyMeFirst := onlyMeSkillFrontmatter(onlyMe)
		if !reflect.DeepEqual(teamFirst, onlyMeFirst) {
			t.Errorf("%q: read first by the team path as %+v, and by the Only me path as %+v", markdown, teamFirst, onlyMeFirst)
		}
	}
}

// storedSkill saves a SKILL.md in a blob store of its own, and returns a
// reader of that store, a team skill with the file, and the file's hash.
func storedSkill(t *testing.T, markdown string) (Reader, Object, string) {
	t.Helper()
	store := &Store{Blobs: &Blobs{Root: t.TempDir()}}
	project := "8f0d5a52-6d8f-4a8e-9a4e-3c9f1d2b7e10"
	hash, err := store.Blobs.Put(project, []byte(markdown))
	if err != nil {
		t.Fatal(err)
	}
	file := Object{"path": "SKILL.md", "hash": hash, "size": len(markdown)}
	return Reader{Store: store}, Object{"kind": "skill", "projectId": project, "files": []any{file}}, hash
}

// forgetSkillFrontmatter drops a SKILL.md's entry from the cache.
func forgetSkillFrontmatter(hash string) {
	skillFrontmatters.Lock()
	defer skillFrontmatters.Unlock()
	if entry, found := skillFrontmatters.entries[hash]; found {
		delete(skillFrontmatters.entries, hash)
		skillFrontmatters.size -= cachedFrontmatterSize(hash, entry)
	}
}
