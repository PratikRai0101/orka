package server

import (
	"regexp"
	"strconv"
	"strings"
	"unicode/utf8"
)

// A host using the MCP skills extension reads a skill's SKILL.md with the
// MCP SDK's own frontmatter reader, a subset of YAML, and refuses the skill
// unless the reader accepts it and reads what the skill's entry lists. The
// SDK's servers build entries with the same reader. readFrontmatterSubset
// follows that reader in the TypeScript SDK 2.4.0
// (core-internal/src/ext/skills/frontmatter.ts) step for step, so Hosted MCP
// serves a skill only when a host's check passes.

// frontmatterRefusal is frontmatter the SDK's reader refuses. Reading stops
// at the first, where the SDK throws.
type frontmatterRefusal string

func (r frontmatterRefusal) Error() string { return string(r) }

func refuseFrontmatter(reason string) { panic(frontmatterRefusal(reason)) }

const (
	subsetTabIndent     = "tabs cannot be used for indentation"
	subsetUnclosedQuote = "a quoted value must close on the same line"
	subsetUnclosedFlow  = "a flow collection must close on the same line"
	// subsetFlowSeparators end a plain scalar after ":" in a flow collection.
	subsetFlowSeparators = " \t,[]{}"
	// jsLineBreaks end a line for a JavaScript regular expression.
	jsLineBreaks = "\n\r\u2028\u2029"
)

// subsetLine is one line of the YAML: its leading spaces, the text after its
// leading spaces and tabs, and the whole line.
type subsetLine struct {
	indent    int
	text, raw string
}

// subsetBlockHeader is a block scalar's header line. JavaScript's "." stops
// at any of jsLineBreaks.
var subsetBlockHeader = regexp.MustCompile("^([>|])([+-]?)(?:[\\t ]+#[^\\n\\r\u2028\u2029]*)?[\\t ]*$")

// subsetEscapes are the one-character escapes of a double-quoted scalar.
var subsetEscapes = map[byte]string{
	'0': "\x00", 'a': "\a", 'b': "\b", 't': "\t", '\t': "\t", 'n': "\n", 'v': "\v", 'f': "\f", 'r': "\r", 'e': "\x1b",
	' ': " ", '"': "\"", '/': "/", '\\': "\\", 'N': "\u0085", '_': "\u00a0", 'L': "\u2028", 'P': "\u2029",
}

// readFrontmatterSubset reads a SKILL.md's frontmatter as the SDK's reader
// does, or returns the refusal where the reader would throw.
func readFrontmatterSubset(markdown string) (fields Object, err error) {
	defer func() {
		if recovered := recover(); recovered != nil {
			refusal, ok := recovered.(frontmatterRefusal)
			if !ok {
				panic(recovered)
			}
			fields, err = nil, refusal
		}
	}()
	raws := strings.Split(subsetFrontmatter(markdown), "\n")
	if raws[len(raws)-1] == "" {
		raws = raws[:len(raws)-1]
	}
	lines := make([]subsetLine, len(raws))
	for i, raw := range raws {
		lines[i] = subsetLine{indent: len(raw) - len(strings.TrimLeft(raw, " ")), text: strings.TrimLeft(raw, " \t"), raw: raw}
	}
	return (&subsetParser{lines: lines}).document(), nil
}

// subsetFrontmatter is the YAML between the opening --- line and the first
// closing one, which may end in spaces or tabs.
func subsetFrontmatter(markdown string) string {
	text := strings.TrimPrefix(strings.ReplaceAll(markdown, "\r\n", "\n"), "\ufeff")
	rest, opened := strings.CutPrefix(text, "---\n")
	if !opened {
		refuseFrontmatter(`SKILL.md must begin with a "---" line`)
	}
	for start := 0; ; {
		if after, found := strings.CutPrefix(rest[start:], "---"); found {
			if after = strings.TrimLeft(after, " \t"); after == "" || strings.IndexAny(after, jsLineBreaks) == 0 {
				return rest[:start]
			}
		}
		next := strings.IndexAny(rest[start:], jsLineBreaks)
		if next < 0 {
			refuseFrontmatter(`frontmatter has no closing "---" line`)
		}
		_, size := utf8.DecodeRuneInString(rest[start+next:])
		start += next + size
	}
}

type subsetParser struct {
	lines []subsetLine
	index int
}

func (p *subsetParser) document() Object {
	first, found := p.peek()
	if !found {
		return Object{}
	}
	// YAML drops a byte order mark before the first content, so the SDK
	// refuses one rather than read it into the first key.
	if strings.HasPrefix(first.text, "\ufeff") {
		refuseFrontmatter("a byte order mark inside the frontmatter is not supported")
	}
	if subsetSequenceItem(first.text) || !subsetHasKey(first.text) {
		refuseFrontmatter("frontmatter must be a mapping of keys to values")
	}
	fields := p.mapping(first.indent, 0)
	if _, extra := p.peek(); extra {
		refuseFrontmatter("unexpected content")
	}
	return fields
}

// peek passes over blank and comment lines to the next line, if any.
func (p *subsetParser) peek() (subsetLine, bool) {
	for p.index < len(p.lines) && (p.lines[p.index].text == "" || strings.HasPrefix(p.lines[p.index].text, "#")) {
		p.index++
	}
	if p.index == len(p.lines) {
		return subsetLine{}, false
	}
	line := p.lines[p.index]
	if subsetTabIndented(line) {
		refuseFrontmatter(subsetTabIndent)
	}
	return line, true
}

func (p *subsetParser) mapping(indent, depth int) Object {
	checkSubsetDepth(depth)
	fields := Object{}
	for line, found := p.peek(); found && line.indent >= indent; line, found = p.peek() {
		if line.indent > indent {
			refuseFrontmatter("unexpected indentation")
		}
		if subsetSequenceItem(line.text) {
			break
		}
		key, rest, keyed := subsetKey(line.text)
		if !keyed {
			refuseFrontmatter(`expected "key: value"`)
		}
		if _, repeated := fields[key]; repeated {
			refuseFrontmatter("duplicate key")
		}
		p.index++
		fields[key] = p.value(rest, indent, depth+1, true)
	}
	return fields
}

func (p *subsetParser) sequence(indent, depth int) []any {
	checkSubsetDepth(depth)
	items := []any{}
	for line, found := p.peek(); found && line.indent >= indent; line, found = p.peek() {
		if line.indent > indent {
			refuseFrontmatter("unexpected indentation")
		}
		if !subsetSequenceItem(line.text) {
			break
		}
		after := line.text[1:]
		rest := strings.TrimLeft(after, " \t")
		column := line.indent + 1 + len(after) - len(rest)
		if rest != "" && !strings.HasPrefix(rest, "#") && (subsetSequenceItem(rest) || subsetHasKey(rest)) {
			// "- key: value" or "- - item": a block node that starts at column.
			if strings.HasPrefix(strings.TrimLeft(after, " "), "\t") {
				refuseFrontmatter(subsetTabIndent)
			}
			p.lines[p.index] = subsetLine{indent: column, text: rest, raw: line.raw}
			if subsetSequenceItem(rest) {
				items = append(items, p.sequence(column, depth+1))
			} else {
				items = append(items, p.mapping(column, depth+1))
			}
			continue
		}
		p.index++
		items = append(items, p.value(rest, indent, depth+1, false))
	}
	return items
}

// value reads what follows a key or a sequence item's "-".
func (p *subsetParser) value(rest string, parentIndent, depth int, compactSequence bool) any {
	if rest == "" || strings.HasPrefix(rest, "#") {
		next, found := p.peek()
		if found && next.indent > parentIndent {
			return p.indented(parentIndent, depth)
		}
		if compactSequence && found && next.indent == parentIndent && subsetSequenceItem(next.text) {
			return p.sequence(parentIndent, depth)
		}
		return nil
	}
	switch first := rest[0]; {
	case first == '|' || first == '>':
		return p.blockScalar(rest, parentIndent)
	case first == '"' || first == '\'':
		value, end := readSubsetQuoted(rest, 0)
		expectSubsetComment(rest[end:])
		return value
	case first == '[' || first == '{':
		value, end := readSubsetFlow(rest, 0, depth)
		expectSubsetComment(rest[end:])
		return value
	case strings.IndexByte("&*!", first) >= 0:
		refuseFrontmatter("anchors, aliases and tags are not supported")
	case strings.IndexByte("%@`,]}", first) >= 0:
		refuseFrontmatter("this character cannot start a plain value")
	case subsetSequenceItem(rest) || rest[0] == '?' && (len(rest) == 1 || rest[1] == ' ' || rest[1] == '\t'):
		refuseFrontmatter("a nested collection must start on its own line")
	}
	return p.plain(rest, parentIndent)
}

func (p *subsetParser) indented(parentIndent, depth int) any {
	line, _ := p.peek()
	if subsetSequenceItem(line.text) {
		return p.sequence(line.indent, depth)
	}
	if subsetHasKey(line.text) {
		return p.mapping(line.indent, depth)
	}
	p.index++
	return p.value(line.text, parentIndent, depth, false)
}

// plain reads a plain scalar, folding its continuation lines.
func (p *subsetParser) plain(first string, parentIndent int) any {
	value := stripSubsetComment(first)
	checkSubsetPlain(value)
	commented := subsetCommentAt(first) >= 0
	blanks := 0
	for p.index < len(p.lines) {
		next := p.lines[p.index]
		if next.text == "" {
			blanks++
			p.index++
			continue
		}
		if next.indent <= parentIndent || strings.HasPrefix(next.text, "#") {
			break
		}
		if subsetTabIndented(next) {
			refuseFrontmatter(subsetTabIndent)
		}
		if commented {
			refuseFrontmatter("a comment ends a plain value")
		}
		part := stripSubsetComment(next.text)
		checkSubsetPlain(part)
		commented = subsetCommentAt(next.text) >= 0
		if blanks > 0 {
			value += strings.Repeat("\n", blanks)
		} else {
			value += " "
		}
		value += part
		blanks = 0
		p.index++
	}
	return resolveSubsetPlain(value)
}

func (p *subsetParser) blockScalar(header string, parentIndent int) string {
	match := subsetBlockHeader.FindStringSubmatch(header)
	if match == nil {
		refuseFrontmatter("invalid block scalar header")
	}
	contents := []string{}
	contentIndent, leadingWidth := -1, 0
	for p.index < len(p.lines) {
		next := p.lines[p.index]
		spacesOnly := next.indent == len(next.raw)
		if contentIndent == -1 && !spacesOnly && next.indent > parentIndent {
			contentIndent = next.indent
			if leadingWidth > contentIndent {
				refuseFrontmatter("a leading blank line is indented more than the block scalar content")
			}
		}
		switch {
		case contentIndent != -1 && next.indent >= contentIndent:
			contents = append(contents, next.raw[contentIndent:])
		case spacesOnly:
			if contentIndent == -1 {
				leadingWidth = max(leadingWidth, next.indent)
			}
			contents = append(contents, "")
		case subsetTabIndented(next):
			refuseFrontmatter(subsetTabIndent)
		default:
			return foldSubsetBlock(contents, match[1] == ">", match[2])
		}
		p.index++
	}
	return foldSubsetBlock(contents, match[1] == ">", match[2])
}

// foldSubsetBlock joins a block scalar's lines, folded or literal, and applies
// its chomping.
func foldSubsetBlock(contents []string, folded bool, chomping string) string {
	var result strings.Builder
	emptyLines, readContent, moreIndented := 0, false, false
	breaks := func(count int) { result.WriteString(strings.Repeat("\n", count)) }
	// separated is the breaks before a line kept on its own: one after the
	// line before it, if any, and one for each empty line.
	separated := func() int {
		if readContent {
			return emptyLines + 1
		}
		return emptyLines
	}
	for _, content := range contents {
		if content == "" {
			emptyLines++
			continue
		}
		switch {
		case !folded:
			breaks(separated())
		case content[0] == ' ' || content[0] == '\t':
			moreIndented = true
			breaks(separated())
		case moreIndented:
			moreIndented = false
			breaks(emptyLines + 1)
		case emptyLines > 0:
			breaks(emptyLines)
		case readContent:
			result.WriteByte(' ')
		}
		result.WriteString(content)
		readContent, emptyLines = true, 0
	}
	if chomping == "+" {
		breaks(separated())
	} else if chomping == "" && readContent {
		breaks(1)
	}
	return result.String()
}

func checkSubsetDepth(depth int) {
	if depth > skillFrontmatterDepth {
		refuseFrontmatter("nesting deeper than 32 levels is not supported")
	}
}

func subsetTabIndented(line subsetLine) bool {
	return line.indent < len(line.raw) && line.raw[line.indent] == '\t'
}

func subsetSequenceItem(text string) bool {
	return strings.HasPrefix(text, "-") && (len(text) == 1 || text[1] == ' ' || text[1] == '\t')
}

func subsetHasKey(text string) bool {
	_, _, keyed := subsetKey(text)
	return keyed
}

// subsetKey reads "key: rest" at the start of text. It reports no key when
// text isn't one, and refuses a key the SDK refuses.
func subsetKey(text string) (string, string, bool) {
	if text == "" {
		return "", "", false
	}
	switch first := text[0]; {
	case first == '"' || first == '\'':
		key, end := readSubsetQuoted(text, 0)
		after := text[end:]
		if after == ":" || len(after) > 1 && after[0] == ':' && (after[1] == ' ' || after[1] == '\t') {
			return checkSubsetKey(key), strings.TrimLeft(after[1:], " \t"), true
		}
		return "", "", false
	case first == '?':
		refuseFrontmatter(`complex keys ("?") are not supported`)
	case strings.IndexByte("[]{}&*!|>%@`#,", first) >= 0:
		return "", "", false
	}
	for index := 0; index < len(text); index++ {
		switch text[index] {
		case '#':
			if index > 0 && (text[index-1] == ' ' || text[index-1] == '\t') {
				return "", "", false
			}
		case ':':
			if index+1 == len(text) || text[index+1] == ' ' || text[index+1] == '\t' {
				key := strings.TrimRight(text[:index], " \t")
				if key == "" {
					return "", "", false
				}
				return resolveSubsetKey(key), strings.TrimLeft(text[index+1:], " \t"), true
			}
		}
	}
	return "", "", false
}

func checkSubsetKey(key string) string {
	if key == "__proto__" {
		refuseFrontmatter(`the key "__proto__" is not supported`)
	}
	return key
}

// resolveSubsetKey refuses a plain key that doesn't read as a string.
func resolveSubsetKey(raw string) string {
	if _, text := resolveSubsetPlain(raw).(string); !text {
		refuseFrontmatter("a key must be a string")
	}
	return checkSubsetKey(raw)
}

func resolveSubsetPlain(text string) any {
	value, ok := frontmatterScalar(text)
	if !ok {
		refuseFrontmatter("this value cannot be represented in JSON")
	}
	return value
}

func checkSubsetPlain(text string) {
	for index := 0; index < len(text); index++ {
		if text[index] == ':' && (index+1 == len(text) || text[index+1] == ' ' || text[index+1] == '\t') {
			refuseFrontmatter(`a plain value cannot contain ": "`)
		}
	}
}

// subsetCommentAt is where a comment starts: the space or tab before a "#".
func subsetCommentAt(text string) int {
	for index := 1; index < len(text); index++ {
		if text[index] == '#' && (text[index-1] == ' ' || text[index-1] == '\t') {
			return index - 1
		}
	}
	return -1
}

func stripSubsetComment(text string) string {
	if at := subsetCommentAt(text); at >= 0 {
		text = text[:at]
	}
	return strings.TrimRight(text, " \t")
}

func expectSubsetComment(after string) {
	if trimmed := strings.TrimLeft(after, " \t"); trimmed == "" || len(trimmed) < len(after) && trimmed[0] == '#' {
		return
	}
	refuseFrontmatter("unexpected text after the value")
}

func skipSubsetSpaces(text string, index int) int {
	for index < len(text) && (text[index] == ' ' || text[index] == '\t') {
		index++
	}
	return index
}

// readSubsetQuoted reads the quoted scalar at start, which must close on its
// line, and returns it with the index after its closing quote.
func readSubsetQuoted(text string, start int) (string, int) {
	quote := text[start]
	var value strings.Builder
	for index := start + 1; index < len(text); {
		char := text[index]
		switch {
		case quote == '\'' && char == '\'':
			if index+1 < len(text) && text[index+1] == '\'' {
				value.WriteByte('\'')
				index += 2
				continue
			}
			return value.String(), index + 1
		case quote == '"' && char == '"':
			return value.String(), index + 1
		case quote == '"' && char == '\\':
			decoded, length := decodeSubsetEscape(text, index)
			value.WriteString(decoded)
			index += length
			continue
		}
		value.WriteByte(char)
		index++
	}
	refuseFrontmatter(subsetUnclosedQuote)
	return "", 0
}

// decodeSubsetEscape decodes the escape at index. The SDK decodes each
// escape to UTF-16 on its own, so an escaped high surrogate followed at once
// by an escaped low one reads as the pair's character. Any other escaped
// surrogate reads as a lone UTF-16 unit, which JSON from Go can't carry, so
// it is refused here.
func decodeSubsetEscape(text string, index int) (string, int) {
	if index+1 == len(text) {
		refuseFrontmatter(subsetUnclosedQuote)
	}
	if simple, found := subsetEscapes[text[index+1]]; found {
		return simple, 2
	}
	point, length := decodeSubsetCodePoint(text, index)
	if point >= 0xdc00 && point <= 0xdfff {
		refuseFrontmatter("invalid escape")
	}
	if point >= 0xd800 && point <= 0xdbff {
		next := index + length
		if next+1 >= len(text) || text[next] != '\\' || text[next+1] != 'u' && text[next+1] != 'U' {
			refuseFrontmatter("invalid escape")
		}
		low, lowLength := decodeSubsetCodePoint(text, next)
		if low < 0xdc00 || low > 0xdfff {
			refuseFrontmatter("invalid escape")
		}
		return string(rune(0x10000 + (point-0xd800)<<10 + (low - 0xdc00))), length + lowLength
	}
	return string(rune(point)), length
}

// decodeSubsetCodePoint decodes the \x, \u or \U escape at index to its code
// point, a surrogate included, as the SDK's String.fromCodePoint takes it.
func decodeSubsetCodePoint(text string, index int) (uint64, int) {
	width := map[byte]int{'x': 2, 'u': 4, 'U': 8}[text[index+1]]
	if width == 0 {
		refuseFrontmatter("unknown escape")
	}
	hex := text[index+2 : min(index+2+width, len(text))]
	point, err := strconv.ParseUint(hex, 16, 32)
	if len(hex) != width || err != nil || point > utf8.MaxRune {
		refuseFrontmatter("invalid escape")
	}
	return point, 2 + width
}

// readSubsetFlow reads the one-line flow collection at start, and returns it
// with the index after its closing bracket.
func readSubsetFlow(text string, start, depth int) (any, int) {
	checkSubsetDepth(depth)
	sequence := text[start] == '['
	closing := byte('}')
	if sequence {
		closing = ']'
	}
	items, fields := []any{}, Object{}
	collection := func() any {
		if sequence {
			return items
		}
		return fields
	}
	index := skipSubsetSpaces(text, start+1)
	if index < len(text) && text[index] == closing {
		return collection(), index + 1
	}
	for {
		if sequence {
			value, end := readSubsetFlowValue(text, index, depth)
			items = append(items, value)
			index = skipSubsetSpaces(text, end)
		} else {
			key, colon := readSubsetFlowKey(text, index)
			value, end := readSubsetFlowValue(text, colon+1, depth)
			if _, repeated := fields[key]; repeated {
				refuseFrontmatter("duplicate key")
			}
			fields[key] = value
			index = skipSubsetSpaces(text, end)
		}
		switch {
		case index == len(text):
			refuseFrontmatter(subsetUnclosedFlow)
		case text[index] == ',':
			if index = skipSubsetSpaces(text, index+1); index < len(text) && text[index] == closing {
				return collection(), index + 1
			}
		case text[index] == closing:
			return collection(), index + 1
		default:
			refuseFrontmatter("unexpected character in a flow collection")
		}
	}
}

// readSubsetFlowKey reads a flow mapping's key, and returns it with the
// index of its colon.
func readSubsetFlowKey(text string, start int) (string, int) {
	index := skipSubsetSpaces(text, start)
	if index == len(text) {
		refuseFrontmatter(subsetUnclosedFlow)
	}
	switch text[index] {
	case '"', '\'':
		key, end := readSubsetQuoted(text, index)
		colon := skipSubsetSpaces(text, end)
		if colon == len(text) || text[colon] != ':' {
			refuseFrontmatter(`expected ": " after a key in a flow mapping`)
		}
		return checkSubsetKey(key), colon
	case '[', '{':
		refuseFrontmatter("complex keys are not supported")
	}
	checkSubsetFlowPlainStart(text, index)
	end := scanSubsetFlowPlain(text, index)
	raw := strings.TrimRight(text[index:end], " \t")
	if raw == "" || end == len(text) || text[end] != ':' || end+1 == len(text) || text[end+1] != ' ' && text[end+1] != '\t' {
		refuseFrontmatter(`expected "key: value" in a flow mapping`)
	}
	return resolveSubsetKey(raw), end
}

func readSubsetFlowValue(text string, start, depth int) (any, int) {
	index := skipSubsetSpaces(text, start)
	if index == len(text) {
		refuseFrontmatter(subsetUnclosedFlow)
	}
	switch text[index] {
	case '[', '{':
		return readSubsetFlow(text, index, depth+1)
	case '"', '\'':
		return readSubsetQuoted(text, index)
	}
	checkSubsetFlowPlainStart(text, index)
	end := scanSubsetFlowPlain(text, index)
	if end < len(text) && text[end] == ':' {
		refuseFrontmatter("mappings inside flow collections are not supported")
	}
	raw := strings.TrimRight(text[index:end], " \t")
	if raw == "" {
		refuseFrontmatter("empty value in a flow collection")
	}
	return resolveSubsetPlain(raw), end
}

func checkSubsetFlowPlainStart(text string, index int) {
	char, next := text[index], byte(' ')
	if index+1 < len(text) {
		next = text[index+1]
	}
	if strings.IndexByte("&*!", char) >= 0 {
		refuseFrontmatter("anchors, aliases and tags are not supported")
	}
	if strings.IndexByte("|>%@`#", char) >= 0 || strings.IndexByte("-?:", char) >= 0 && strings.IndexByte(subsetFlowSeparators, next) >= 0 {
		refuseFrontmatter("this character cannot start a plain value in a flow collection")
	}
}

// scanSubsetFlowPlain finds the end of a plain scalar in a flow collection.
func scanSubsetFlowPlain(text string, index int) int {
	end := index
	for ; end < len(text); end++ {
		char := text[end]
		if strings.IndexByte(",[]{}", char) >= 0 || char == '#' && end > 0 && (text[end-1] == ' ' || text[end-1] == '\t') {
			break
		}
		if char == ':' && (end+1 == len(text) || strings.IndexByte(subsetFlowSeparators, text[end+1]) >= 0) {
			break
		}
	}
	return end
}
