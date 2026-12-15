package server

import (
	"bytes"
	"encoding/json"
	"regexp"
	"slices"
	"strings"
)

// Native session snapshots that the service validates before accepting. Each
// uses one non-executable session.jsonl under a logical path named after its
// source. Claude and Codex keep their existing lineage-aware format. Plans
// from these sources are Markdown and are not decoded here.
var nativeSnapshotSources = []string{"pi", "opencode", "antigravity"}

var openCodeSessionID = regexp.MustCompile(`^ses_[A-Za-z0-9]{1,64}$`)

func nativeSnapshotSource(source any) bool {
	value, ok := source.(string)
	return ok && slices.Contains(nativeSnapshotSources, value)
}

func validNativeSnapshotPath(source, path, resourceID string) bool {
	if source == "pi" && path == "copies/"+resourceID {
		// Pi copies created before Pi had its own copy path remain editable.
		return true
	}
	return strings.HasPrefix(path, source+"/")
}

func absoluteDirectory(path string) bool {
	return strings.HasPrefix(path, "/") && !slices.Contains(strings.Split(path, "/"), "..")
}

// sessionLines checks the shared session.jsonl bundle and calls visit for
// each non-empty record decoded with the desktop's JSON limits.
func (s *Store) sessionLines(q *Queries, project string, files []any, label string, visit func(Object) bool) bool {
	if !q.Require(len(files) == 1 && field(files[0], "path") == "session.jsonl" && !flag(field(files[0], "executable")), 422, "Invalid "+label+" session bundle") {
		return false
	}
	file := object(files[0])
	data := s.readBlob(q, project, text(file["hash"]))
	if !q.Require(len(data) > 0 && int64(len(data)) == number(file["size"]) && data[len(data)-1] == '\n', 422, "Invalid session boundary") {
		return false
	}
	for line := range bytes.SplitSeq(data, []byte("\n")) {
		if len(line) == 0 {
			continue
		}
		if !q.Require(piRecordFitsDesktop(line), 422, "Cannot decode the session. Open the original in Orka.") {
			return false
		}
		value, err := decode(line)
		if !q.Require(err == nil, 422, "Cannot decode the session. Open the original in Orka.") {
			return false
		}
		record := object(value)
		if !q.Require(record != nil, 422, "Invalid "+label+" session record") || !visit(record) {
			return false
		}
	}
	return true
}

// OpenCode snapshots are its session export split into one record per line:
// a header naming the session and its directory alongside the exported info,
// then each exported message in order. Only user prompts and assistant text
// belong in the readable view.
func (s *Store) readOpenCodeSession(q *Queries, project string, files []any, includeMessages bool) []SessionMessage {
	messages := []SessionMessage{}
	seen := map[string]bool{}
	headerSeen := false
	ok := s.sessionLines(q, project, files, "OpenCode", func(record Object) bool {
		if !headerSeen {
			info := object(record["info"])
			id, cwd := text(record["id"]), text(record["cwd"])
			headerSeen = q.Require(text(record["type"]) == "opencode.session" && record["version"] == json.Number("1") &&
				openCodeSessionID.MatchString(id) && absoluteDirectory(cwd) && info != nil &&
				text(info["id"]) == id && text(field(info["location"], "directory")) == cwd, 422, "Unknown OpenCode session format")
			return headerSeen
		}
		message := object(record["message"])
		id, kind := text(message["id"]), text(message["type"])
		if !q.Require(text(record["type"]) == "opencode.message" && message != nil && id != "" && kind != "" && !seen[id], 422, "Invalid OpenCode session message") {
			return false
		}
		seen[id] = true
		if kind == "user" {
			if _, ok := message["text"].(string); !q.Require(ok, 422, "Invalid OpenCode user text") {
				return false
			}
		}
		if kind == "assistant" {
			if _, ok := message["content"].([]any); !q.Require(ok, 422, "Invalid OpenCode assistant content") {
				return false
			}
		}
		if !includeMessages {
			return true
		}
		switch kind {
		case "user":
			if body := trim(text(message["text"])); body != "" {
				messages = append(messages, SessionMessage{"user", body})
			}
		case "assistant":
			parts := []string{}
			for _, raw := range array(message["content"]) {
				if part := object(raw); text(part["type"]) == "text" {
					if body := trim(text(part["text"])); body != "" {
						parts = append(parts, body)
					}
				}
			}
			if len(parts) > 0 {
				messages = append(messages, SessionMessage{"assistant", strings.Join(parts, "\n\n")})
			}
		}
		return true
	})
	if !ok || !q.Require(headerSeen, 422, "Missing OpenCode session header") || !includeMessages {
		return nil
	}
	return messages
}

// Antigravity stores conversations as protobuf steps. The desktop decodes the
// user inputs, replies and tool calls it understands into JSON records so the
// snapshot can be redacted. These snapshots are readable, not resumable.
func (s *Store) readAntigravitySession(q *Queries, project string, files []any, includeMessages bool) []SessionMessage {
	messages := []SessionMessage{}
	headerSeen := false
	last := int64(-1)
	ok := s.sessionLines(q, project, files, "Antigravity", func(record Object) bool {
		if !headerSeen {
			surface := text(record["surface"])
			headerSeen = q.Require(text(record["type"]) == "antigravity.conversation" && record["version"] == json.Number("1") &&
				validUUID(text(record["id"])) && absoluteDirectory(text(record["cwd"])) &&
				(surface == "app" || surface == "cli" || surface == "ide"), 422, "Unknown Antigravity conversation format")
			return headerSeen
		}
		index, isIndex := record["index"].(json.Number)
		step, err := index.Int64()
		role := text(record["role"])
		if !q.Require(text(record["type"]) == "antigravity.step" && isIndex && err == nil && step > last &&
			(role == "user" || role == "assistant" || role == "tool"), 422, "Invalid Antigravity conversation step") {
			return false
		}
		if role == "user" {
			if _, ok := record["text"].(string); !q.Require(ok, 422, "Invalid Antigravity user text") {
				return false
			}
		}
		last = step
		if includeMessages && role != "tool" {
			if body := trim(text(record["text"])); body != "" {
				messages = append(messages, SessionMessage{role, body})
			}
		}
		return true
	})
	if !ok || !q.Require(headerSeen, 422, "Missing Antigravity conversation header") || !includeMessages {
		return nil
	}
	return messages
}

func (s *Store) readNativeSnapshot(q *Queries, project string, resource Object, includeMessages bool) []SessionMessage {
	files := array(resource["files"])
	switch resource["source"] {
	case "pi":
		return s.readPiSession(q, project, files, includeMessages)
	case "opencode":
		return s.readOpenCodeSession(q, project, files, includeMessages)
	case "antigravity":
		return s.readAntigravitySession(q, project, files, includeMessages)
	}
	return nil
}

// validateNativeSnapshot rejects a Pi, OpenCode or Antigravity session whose
// bytes the desktop and the reader could not decode.
func (s *Store) validateNativeSnapshot(q *Queries, project string, resource Object) bool {
	if q.Err() == nil && resource["kind"] == "session" && nativeSnapshotSource(resource["source"]) && resource["sessionFormat"] != cloudTranscriptFormat && !flag(resource["deleted"]) {
		s.readNativeSnapshot(q, project, resource, false)
	}
	return q.Err() == nil
}
