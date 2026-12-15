package server

import (
	"bytes"
	"encoding/json"
	"errors"
	"io"
	"math"
	"math/big"
	"net/url"
	"path"
	"reflect"
	"regexp"
	"slices"
	"strconv"
	"strings"
	"sync"
	"unicode/utf8"

	yaml "go.yaml.in/yaml/v3"
)

// A listed skill carries the fields the MCP skills extension builds on: its
// skill:// URI, its SKILL.md frontmatter rendered as JSON, and for each file
// a SHA-256 digest of the bytes get_skill_file serves and whether it is a
// script. The frontmatter is written by the skill's author: it belongs in
// tool results, never in the server's instructions.

const (
	// skillFrontmatterLimit caps the YAML between the --- lines, as the
	// skill link check does.
	skillFrontmatterLimit = 32_768
	// skillFrontmatterDepth caps how deeply frontmatter values nest.
	skillFrontmatterDepth = 32
	// skillFrontmatterCacheBytes caps the frontmatter kept in memory.
	skillFrontmatterCacheBytes = 4 << 20
)

// skillDocumentExtensions are the file types that are clearly not code:
// Markdown, plain text, JSON, YAML, TOML, CSV, common raster images and PDF.
// They are compared in any case. An SVG isn't one, since it can hold script.
var skillDocumentExtensions = []string{
	".csv", ".gif", ".jpeg", ".jpg", ".json", ".markdown", ".md", ".pdf", ".png", ".toml", ".txt", ".webp", ".yaml", ".yml",
}

// skillScript says whether a skill file may be code. One marked executable
// is. Otherwise an empty file, which can't run anything, isn't, and a file is
// when it sits under the skill's scripts/ folder or its name doesn't end in a
// document extension. Folder and extension match in any case. The callers
// leave operating-system metadata out first, since it is no part of a skill.
func skillScript(filePath string, size int64, executable bool) bool {
	if executable {
		return true
	}
	if size == 0 {
		return false
	}
	lower := strings.ToLower(filePath)
	return strings.HasPrefix(lower, "scripts/") || !slices.Contains(skillDocumentExtensions, path.Ext(lower))
}

// skillFrontmatter is a SKILL.md's YAML frontmatter.
type skillFrontmatter struct {
	// JSON renders every field. It is nil when the file has no frontmatter,
	// or it is malformed or too large.
	JSON json.RawMessage
	Name string
	// Servable says the frontmatter follows the rules the MCP skills
	// extension holds a skill to, so the skill has a skill:// URI.
	Servable bool
}

// validSkillName follows the Agent Skills rules: 1 to 64 lowercase letters,
// digits and hyphens, with no hyphen at either end and none doubled.
func validSkillName(name string) bool {
	if name == "" || len(name) > 64 || name[0] == '-' || name[len(name)-1] == '-' || strings.Contains(name, "--") {
		return false
	}
	for _, c := range name {
		if (c < 'a' || c > 'z') && (c < '0' || c > '9') && c != '-' {
			return false
		}
	}
	return true
}

// parseSkillFrontmatter reads the YAML between a SKILL.md's opening and
// closing --- lines. Only a mapping with string keys and plain values is
// rendered: anchors, aliases, merge keys and other tags make it malformed.
// A SKILL.md has frontmatter only when it is text the catalog reads, at most
// 1,000,000 bytes of UTF-8 without NUL, so a team skill and an Only me skill
// with the same bytes, which share a cache entry, read the same.
func parseSkillFrontmatter(data []byte) skillFrontmatter {
	if len(data) > 1_000_000 || !utf8.Valid(data) || bytes.IndexByte(data, 0) >= 0 {
		return skillFrontmatter{}
	}
	block, ok := skillFrontmatterBlock(data)
	if !ok {
		return skillFrontmatter{}
	}
	decoder := yaml.NewDecoder(bytes.NewReader(block))
	var document yaml.Node
	if decoder.Decode(&document) != nil || !errors.Is(decoder.Decode(new(yaml.Node)), io.EOF) ||
		len(document.Content) != 1 || document.Content[0].Kind != yaml.MappingNode {
		return skillFrontmatter{}
	}
	value, ok := frontmatterValue(document.Content[0], 0)
	if !ok {
		return skillFrontmatter{}
	}
	var rendered bytes.Buffer
	encoder := json.NewEncoder(&rendered)
	encoder.SetEscapeHTML(false)
	if encoder.Encode(value) != nil {
		return skillFrontmatter{}
	}
	fields := value.(Object)
	name, _ := fields["name"].(string)
	return skillFrontmatter{JSON: bytes.TrimSuffix(rendered.Bytes(), []byte("\n")), Name: name,
		Servable: servableFrontmatter(fields) && readsAsListed(data, fields)}
}

// readsAsListed says the MCP SDK's own reader reads the SKILL.md's
// frontmatter as these fields, so a host's check of the file against the
// skill's entry passes.
func readsAsListed(data []byte, fields Object) bool {
	read, err := readFrontmatterSubset(string(data))
	return err == nil && reflect.DeepEqual(read, fields)
}

// servableFrontmatter says a frontmatter follows the Agent Skills rules the
// MCP SDK checks of every skill entry: a valid name, a description of 1 to
// 1,024 characters, and when present, a compatibility of 1 to 500 characters
// and metadata that maps strings to strings. It counts UTF-16 code units,
// never fewer than the SDK's characters, so it serves no skill the SDK
// refuses.
func servableFrontmatter(fields Object) bool {
	name, _ := fields["name"].(string)
	description, _ := fields["description"].(string)
	if !validSkillName(name) || description == "" || jsLength(description) > 1024 {
		return false
	}
	if compatibility, present := fields["compatibility"]; present {
		if text, ok := compatibility.(string); !ok || text == "" || jsLength(text) > 500 {
			return false
		}
	}
	if metadata, present := fields["metadata"]; present {
		entries, ok := metadata.(Object)
		if !ok {
			return false
		}
		for _, value := range entries {
			if _, ok := value.(string); !ok {
				return false
			}
		}
	}
	return true
}

// skillFrontmatterBlock finds the frontmatter, within the limit, after an
// optional byte order mark.
func skillFrontmatterBlock(data []byte) ([]byte, bool) {
	data = bytes.TrimPrefix(data, []byte("\xef\xbb\xbf"))
	first, rest, found := bytes.Cut(data, []byte("\n"))
	if !found || !bytes.Equal(bytes.TrimRight(first, " \t\r"), []byte("---")) {
		return nil, false
	}
	for end := 0; end <= len(rest) && end <= skillFrontmatterLimit; {
		line, _, more := bytes.Cut(rest[end:], []byte("\n"))
		if bytes.Equal(bytes.TrimRight(line, " \t\r"), []byte("---")) {
			return rest[:end], true
		}
		if !more {
			break
		}
		end += len(line) + 1
	}
	return nil, false
}

// frontmatterValue renders a YAML node as a JSON value: quoted and block
// scalars as written, and plain ones as frontmatterScalar reads them. A
// scalar tagged !!null, !!bool, !!int or !!float must read as that type, and
// one tagged !!str or !!timestamp stays the text it was written as. A
// collection may be tagged only with its own kind, !!map or !!seq.
func frontmatterValue(node *yaml.Node, depth int) (any, bool) {
	if node.Anchor != "" || depth > skillFrontmatterDepth {
		return nil, false
	}
	if node.Style&yaml.TaggedStyle != 0 && (node.Kind == yaml.MappingNode && node.ShortTag() != "!!map" ||
		node.Kind == yaml.SequenceNode && node.ShortTag() != "!!seq") {
		return nil, false
	}
	switch node.Kind {
	case yaml.MappingNode:
		fields := Object{}
		for i := 0; i+1 < len(node.Content); i += 2 {
			key := node.Content[i]
			if _, repeated := fields[key.Value]; !frontmatterKey(key) || repeated {
				return nil, false
			}
			value, ok := frontmatterValue(node.Content[i+1], depth+1)
			if !ok {
				return nil, false
			}
			fields[key.Value] = value
		}
		return fields, true
	case yaml.SequenceNode:
		items := []any{}
		for _, item := range node.Content {
			value, ok := frontmatterValue(item, depth+1)
			if !ok {
				return nil, false
			}
			items = append(items, value)
		}
		return items, true
	case yaml.ScalarNode:
		if node.Style&yaml.TaggedStyle == 0 {
			if node.Style != 0 {
				return node.Value, true
			}
			return frontmatterScalar(node.Value)
		}
		value, ok := frontmatterScalar(node.Value)
		switch node.ShortTag() {
		case "!!str", "!!timestamp":
			return node.Value, true
		case "!!null":
			return nil, ok && value == nil
		case "!!bool":
			_, typed := value.(bool)
			return value, ok && typed
		case "!!int":
			return value, ok && (yamlInteger.MatchString(node.Value) || yamlOctal.MatchString(node.Value) || yamlHexadecimal.MatchString(node.Value))
		case "!!float":
			_, typed := value.(float64)
			return value, ok && typed
		}
	}
	return nil, false
}

// frontmatterKey says a mapping key is a string: quoted, tagged !!str, or
// plain text YAML 1.2 reads as a string, other than a merge key.
func frontmatterKey(key *yaml.Node) bool {
	if key.Kind != yaml.ScalarNode || key.Anchor != "" {
		return false
	}
	if key.Style&yaml.TaggedStyle != 0 {
		return key.ShortTag() == "!!str"
	}
	if key.Style != 0 {
		return true
	}
	value, _ := frontmatterScalar(key.Value)
	_, text := value.(string)
	return text && key.Value != "<<"
}

// The YAML 1.2 core schema's spellings of null, booleans and numbers.
var (
	yamlNull         = regexp.MustCompile(`^(?:~|null|Null|NULL)$`)
	yamlTrue         = regexp.MustCompile(`^(?:true|True|TRUE)$`)
	yamlFalse        = regexp.MustCompile(`^(?:false|False|FALSE)$`)
	yamlInteger      = regexp.MustCompile(`^[+-]?[0-9]+$`)
	yamlOctal        = regexp.MustCompile(`^0o[0-7]+$`)
	yamlHexadecimal  = regexp.MustCompile(`^0x[0-9A-Fa-f]+$`)
	yamlFloat        = regexp.MustCompile(`^[+-]?(?:\.[0-9]+|[0-9]+(?:\.[0-9]*)?)(?:[Ee][+-]?[0-9]+)?$`)
	yamlSpecialFloat = regexp.MustCompile(`^(?:[+-]?\.(?:inf|Inf|INF)|\.(?:nan|NaN|NAN))$`)
)

// frontmatterScalar reads a plain scalar with the YAML 1.2 core schema, as
// the MCP SDK's frontmatter reader does: null, booleans and numbers in the
// schema's spellings, and any other text as a string. A number is the one
// JavaScript reads, and false means JSON can't hold it: .inf, .nan or one
// too large, such as 1e999.
func frontmatterScalar(text string) (any, bool) {
	var number float64
	switch {
	case text == "" || yamlNull.MatchString(text):
		return nil, true
	case yamlTrue.MatchString(text):
		return true, true
	case yamlFalse.MatchString(text):
		return false, true
	case yamlInteger.MatchString(text) || yamlFloat.MatchString(text):
		number, _ = strconv.ParseFloat(text, 64)
	case yamlOctal.MatchString(text) || yamlHexadecimal.MatchString(text):
		base := 8
		if text[1] == 'x' {
			base = 16
		}
		integer, _ := new(big.Int).SetString(text[2:], base)
		number, _ = new(big.Float).SetInt(integer).Float64()
	case yamlSpecialFloat.MatchString(text):
		return nil, false
	default:
		return text, true
	}
	return number, !math.IsInf(number, 0)
}

// skillFrontmatters keeps parsed frontmatter by its SKILL.md's SHA-256,
// which fixes the bytes, so a listing reads each SKILL.md once.
var skillFrontmatters = struct {
	sync.Mutex
	entries map[string]skillFrontmatter
	size    int
}{entries: map[string]skillFrontmatter{}}

func cachedFrontmatterSize(hash string, frontmatter skillFrontmatter) int {
	return len(hash) + len(frontmatter.JSON) + len(frontmatter.Name) + 64
}

// cachedSkillFrontmatter returns the frontmatter of the SKILL.md with this
// hash, reading the file only when the cache doesn't have it. A file read
// that fails isn't kept.
func cachedSkillFrontmatter(hash string, read func() ([]byte, bool)) skillFrontmatter {
	skillFrontmatters.Lock()
	frontmatter, found := skillFrontmatters.entries[hash]
	skillFrontmatters.Unlock()
	if found {
		return frontmatter
	}
	data, ok := read()
	if !ok {
		return skillFrontmatter{}
	}
	frontmatter = parseSkillFrontmatter(data)
	size := cachedFrontmatterSize(hash, frontmatter)
	skillFrontmatters.Lock()
	defer skillFrontmatters.Unlock()
	if _, found := skillFrontmatters.entries[hash]; !found {
		for key, entry := range skillFrontmatters.entries {
			if skillFrontmatters.size+size <= skillFrontmatterCacheBytes {
				break
			}
			delete(skillFrontmatters.entries, key)
			skillFrontmatters.size -= cachedFrontmatterSize(key, entry)
		}
		skillFrontmatters.entries[hash] = frontmatter
		skillFrontmatters.size += size
	}
	return frontmatter
}

// skillURI names a skill file: skill://, then each segment percent-encoded.
func skillURI(segments ...string) string {
	escaped := make([]string, len(segments))
	for i, segment := range segments {
		escaped[i] = url.PathEscape(segment)
	}
	return "skill://" + strings.Join(escaped, "/")
}

// describeSkill adds the manifest fields to a listed skill: every file but
// operating-system metadata, with its sha256 digest and script flag, the
// frontmatter when it parses, and the URI of its SKILL.md when the skill can
// be served. The authority and ID name the skill: a project and a resource,
// or personal and an Only me item.
func describeSkill(item Object, files []Object, frontmatter skillFrontmatter, authority, id string) {
	manifest := []Object{}
	for _, file := range files {
		if osMetadata(text(file["path"])) {
			continue
		}
		manifest = append(manifest, merge(file, Object{"sha256": file["hash"],
			"script": skillScript(text(file["path"]), number(file["size"]), flag(file["executable"]))}))
	}
	item["files"] = manifest
	if frontmatter.JSON != nil {
		item["frontmatter"] = frontmatter.JSON
	}
	if frontmatter.Servable {
		item["uri"] = skillURI(authority, id, frontmatter.Name, "SKILL.md")
	}
}
