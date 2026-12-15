package server

import (
	"bytes"
	"compress/gzip"
	"encoding/base64"
	"encoding/json"
	"errors"
	"io"
	"maps"
	"slices"
	"strings"
)

const (
	cloudTranscriptFormat = "orka-transcript-v1"
	privateCloudEncoding  = "gzip-v1"
	privateCloudMaxBytes  = 32_000_000
	cloudToolTextMaxBytes = 32_768
	// Files a session's agent read or changed, relative to its project folder.
	// Sent without tool output so handoffs can point at files by default.
	cloudTranscriptMaxFiles = 1000
)

type privateCloudWrite struct {
	ID                 string          `json:"id"`
	Kind               string          `json:"kind"`
	Title              string          `json:"title"`
	ExpectedRevision   int64           `json:"expectedRevision"`
	Content            json.RawMessage `json:"content"`
	ToolDetailsConsent string          `json:"toolDetailsConsent"`
	// The project this Only me item belongs to. Clients that predate projects
	// on private items leave it out, which keeps the stored project.
	ProjectID *string `json:"projectId"`
}

type privateCloudText struct {
	Text *string `json:"text"`
}

type privateCloudSkillFile struct {
	Path       string  `json:"path"`
	Content    *string `json:"content"`
	Encoding   string  `json:"encoding,omitempty"`
	Executable bool    `json:"executable,omitempty"`
}

type privateCloudSkill struct {
	Files []privateCloudSkillFile `json:"files"`
}

type cloudTranscript struct {
	Format           string      `json:"format"`
	Provider         string      `json:"provider"`
	Turns            []cloudTurn `json:"turns"`
	IncludeToolCalls bool        `json:"includeToolCalls"`
	Files            []string    `json:"files,omitempty"`
}

type cloudTurn struct {
	Role  string      `json:"role"`
	Text  string      `json:"text"`
	Tools []cloudTool `json:"tools,omitempty"`
}

type cloudTool struct {
	Name    string `json:"name"`
	Input   string `json:"input"`
	Output  string `json:"output"`
	IsError bool   `json:"isError"`
}

// Compact team uploads store the provider, so the check on
// orka.team_session_blob_intents has to admit every entry.
var cloudTranscriptProviders = []string{"codex", "claude", "pi", "opencode", "antigravity"}

func privateCloudKind(kind string) bool {
	switch kind {
	case "memory", "instructions", "plan", "skill", "session":
		return true
	default:
		return false
	}
}

func validateCloudTranscript(raw []byte, title string) (cloudTranscript, error) {
	var transcript cloudTranscript
	invalid := errors.New("Invalid readable session transcript")
	if !decodeStrictJSON(raw, &transcript) || transcript.Format != cloudTranscriptFormat ||
		!includes(cloudTranscriptProviders, transcript.Provider) || len(transcript.Turns) == 0 ||
		len(transcript.Turns) > 50_000 {
		return cloudTranscript{}, invalid
	}
	if kind := handoffSecretKind(title); kind != "" {
		return cloudTranscript{}, sessionCredentialRefusal(kind)
	}
	if len(transcript.Files) > cloudTranscriptMaxFiles {
		return cloudTranscript{}, invalid
	}
	seen := map[string]bool{}
	for _, path := range transcript.Files {
		if !safePath(path, false) || len(path) > 1024 || seen[path] {
			return cloudTranscript{}, invalid
		}
		if kind := handoffSecretKind(path); kind != "" {
			return cloudTranscript{}, sessionCredentialRefusal(kind)
		}
		seen[path] = true
	}
	for _, turn := range transcript.Turns {
		if (turn.Role != "user" && turn.Role != "assistant") || (trim(turn.Text) == "" && len(turn.Tools) == 0) ||
			len(turn.Text) > 1_000_000 || (len(turn.Tools) != 0 && (turn.Role != "assistant" || !transcript.IncludeToolCalls)) {
			return cloudTranscript{}, invalid
		}
		if kind := handoffSecretKind(turn.Text); kind != "" {
			return cloudTranscript{}, sessionCredentialRefusal(kind)
		}
		for _, tool := range turn.Tools {
			if trim(tool.Name) == "" || len(tool.Name) > 256 || len(tool.Input) > cloudToolTextMaxBytes || len(tool.Output) > cloudToolTextMaxBytes {
				return cloudTranscript{}, invalid
			}
			for _, value := range []string{tool.Name, tool.Input, tool.Output} {
				if kind := handoffSecretKind(value); kind != "" {
					return cloudTranscript{}, sessionCredentialRefusal(kind)
				}
			}
		}
	}
	return transcript, nil
}

// requestError keeps a refusal that names its status and code, and makes any
// other validation error a 400.
func requestError(err error) error {
	if failure, ok := errors.AsType[*HTTPError](err); ok {
		return failure
	}
	return bad(err.Error())
}

// skillSecretKind names the first high-confidence credential in an Only me
// skill's files. A file in base64 is checked as its decoded bytes.
func skillSecretKind(skill privateCloudSkill) string {
	for _, file := range skill.Files {
		data := *file.Content
		if file.Encoding == "base64" {
			decoded, _ := base64.StdEncoding.Strict().DecodeString(data)
			data = string(decoded)
		}
		if kind := credentialKind(data); kind != "" {
			return kind
		}
	}
	return ""
}

func validatedPrivateCloudSkill(raw []byte) (privateCloudSkill, bool) {
	var skill privateCloudSkill
	if !decodeStrictJSON(raw, &skill) || len(skill.Files) == 0 || len(skill.Files) > 200 {
		return skill, false
	}
	paths := map[string]bool{}
	skillEntry := false
	total := 0
	for _, file := range skill.Files {
		pathKey := strings.ToLower(file.Path)
		if file.Content == nil || !safePath(file.Path, false) || jsLength(file.Path) > 1024 ||
			isEnvPath(file.Path) || strings.ContainsAny(file.Path, `:<>"|?*`) || paths[pathKey] {
			return skill, false
		}
		paths[pathKey] = true
		size := len(*file.Content)
		switch file.Encoding {
		case "", "utf8":
			skillEntry = skillEntry || file.Path == "SKILL.md" && trim(*file.Content) != ""
		case "base64":
			data, err := base64.StdEncoding.Strict().DecodeString(*file.Content)
			if err != nil {
				return skill, false
			}
			size = len(data)
		default:
			return skill, false
		}
		total += size
		if size > 1_000_000 || total > 4_000_000 {
			return skill, false
		}
	}
	for path := range paths {
		for slash := strings.LastIndexByte(path, '/'); slash >= 0; slash = strings.LastIndexByte(path[:slash], '/') {
			if paths[path[:slash]] {
				return skill, false
			}
		}
	}
	return skill, skillEntry
}

func validatedPrivateCloudWrite(raw []byte) (privateCloudWrite, []byte, bool, error) {
	var write privateCloudWrite
	if !decodeStrictJSON(raw, &write) || !validUUID(write.ID) || !privateCloudKind(write.Kind) ||
		write.ExpectedRevision < 0 || trim(write.Title) == "" || jsLength(write.Title) > 500 ||
		strings.ContainsRune(write.Title, 0) || (write.ProjectID != nil && !validUUID(*write.ProjectID)) {
		return write, nil, false, bad("Invalid private cloud item")
	}
	var content any
	requiresPreference := false
	switch write.Kind {
	case "session":
		transcript, err := validateCloudTranscript(write.Content, write.Title)
		if err != nil {
			return write, nil, false, requestError(err)
		}
		if write.ToolDetailsConsent != "" && (write.ToolDetailsConsent != "selected" || !transcript.IncludeToolCalls) {
			return write, nil, false, bad("Invalid session tool details consent")
		}
		requiresPreference = transcript.IncludeToolCalls && write.ToolDetailsConsent != "selected"
		content = transcript
	case "skill":
		skill, valid := validatedPrivateCloudSkill(write.Content)
		if !valid {
			return write, nil, false, bad("Invalid private skill package")
		}
		if kind := skillSecretKind(skill); kind != "" {
			return write, nil, false, credentialRefusal(kind)
		}
		content = skill
	default:
		var body privateCloudText
		if !decodeStrictJSON(write.Content, &body) || body.Text == nil || len(*body.Text) > 1_000_000 {
			return write, nil, false, bad("Invalid private text item")
		}
		if kind := credentialKind(*body.Text); kind != "" {
			return write, nil, false, credentialRefusal(kind)
		}
		content = body
	}
	if write.Kind != "session" && write.ToolDetailsConsent != "" {
		return write, nil, false, bad("Tool details are only available for sessions")
	}
	plain := jsonBytes(content)
	if len(plain) > privateCloudMaxBytes {
		return write, nil, false, &HTTPError{Status: 413, Message: "Private cloud item exceeds size limit"}
	}
	return write, plain, requiresPreference, nil
}

func encodePrivateCloudContent(plain []byte) ([]byte, error) {
	var compressed bytes.Buffer
	writer := gzip.NewWriter(&compressed)
	if _, err := writer.Write(plain); err != nil {
		return nil, err
	}
	if err := writer.Close(); err != nil {
		return nil, err
	}
	return compressed.Bytes(), nil
}

var errPrivateCloudContent = errors.New("private cloud content failed verification")

func decodePrivateCloudContent(encoding string, compressed []byte, size int64, hash string) (Object, error) {
	plain, err := privateCloudPlain(encoding, compressed, size, hash)
	if err != nil {
		return nil, err
	}
	v, err := decode(plain)
	if err != nil || object(v) == nil {
		return nil, errPrivateCloudContent
	}
	return object(v), nil
}

// privateCloudPlain returns the saved JSON of an item once its size and hash
// match what was stored.
func privateCloudPlain(encoding string, compressed []byte, size int64, hash string) ([]byte, error) {
	if encoding != privateCloudEncoding || size <= 0 || size > privateCloudMaxBytes {
		return nil, errPrivateCloudContent
	}
	plain, err := decodeCloudGzip(compressed, size)
	if err != nil || int64(len(plain)) != size || bytesHash(plain) != hash {
		return nil, errPrivateCloudContent
	}
	return plain, nil
}

// samePrivateContent reports whether a team item's files hold exactly what an
// Only me item saved: the same text, or the same skill files, apart from
// operating-system metadata, which is no part of a skill.
func samePrivateContent(kind string, plain []byte, resource Object) bool {
	published := text(resource["kind"])
	digests := map[string]string{}
	for _, file := range array(resource["files"]) {
		digests[text(field(file, "path"))] = text(field(file, "hash"))
	}
	switch {
	case kind == "skill" && published == "skill":
		var skill privateCloudSkill
		if json.Unmarshal(plain, &skill) != nil {
			return false
		}
		maps.DeleteFunc(digests, func(path, _ string) bool { return osMetadata(path) })
		skill.Files = slices.DeleteFunc(skill.Files, func(file privateCloudSkillFile) bool { return osMetadata(file.Path) })
		if len(skill.Files) != len(digests) {
			return false
		}
		for _, file := range skill.Files {
			if file.Content == nil {
				return false
			}
			data := []byte(*file.Content)
			if file.Encoding == "base64" {
				decoded, err := base64.StdEncoding.Strict().DecodeString(*file.Content)
				if err != nil {
					return false
				}
				data = decoded
			}
			if digest, found := digests[file.Path]; !found || digest != bytesHash(data) {
				return false
			}
		}
		return true
	case kind == "plan" && published == "plan", (kind == "memory" || kind == "instructions") && published == "memory":
		var saved privateCloudText
		if json.Unmarshal(plain, &saved) != nil || saved.Text == nil || len(digests) != 1 {
			return false
		}
		for _, digest := range digests {
			return digest == bytesHash([]byte(*saved.Text))
		}
	}
	return false
}

func decodeCloudGzip(compressed []byte, limit int64) ([]byte, error) {
	invalid := errors.New("invalid cloud session compression")
	source := bytes.NewReader(compressed)
	reader, err := gzip.NewReader(source)
	if err != nil {
		return nil, invalid
	}
	defer reader.Close()
	if reader.Name != "" || reader.Comment != "" || len(reader.Extra) != 0 {
		return nil, invalid
	}
	reader.Multistream(false)
	plain, err := io.ReadAll(io.LimitReader(reader, limit+1))
	if err != nil || int64(len(plain)) > limit || source.Len() != 0 {
		return nil, invalid
	}
	return plain, nil
}
