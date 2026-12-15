package server

import (
	"bytes"
	"encoding/json"
	"encoding/json/jsontext"
	"io"
	"slices"
	"strings"
)

// Pi reloads the last persisted entry as its leaf. Earlier entries on other
// branches stay in the snapshot, but do not belong in the readable conversation.
func (s *Store) readPiSession(q *Queries, project string, files []any, includeMessages bool) []SessionMessage {
	if !q.Require(len(files) == 1 && field(files[0], "path") == "session.jsonl" && !flag(field(files[0], "executable")), 422, "Invalid Pi session bundle") {
		return nil
	}
	file := object(files[0])
	data := s.readBlob(q, project, text(file["hash"]))
	if !q.Require(len(data) > 0 && int64(len(data)) == number(file["size"]) && data[len(data)-1] == '\n', 422, "Invalid session boundary") {
		return nil
	}
	type entry struct {
		parent  string
		message SessionMessage
	}
	entries := map[string]entry{}
	leaf := ""
	headerSeen := false
	for line := range bytes.SplitSeq(data, []byte("\n")) {
		if len(line) == 0 {
			continue
		}
		if !q.Require(piRecordFitsDesktop(line), 422, "Cannot decode the session. Open the original in Orka.") {
			return nil
		}
		value, err := decode(line)
		if !q.Require(err == nil, 422, "Cannot decode the session. Open the original in Orka.") {
			return nil
		}
		record := object(value)
		if !headerSeen {
			version, cwd := record["version"], text(record["cwd"])
			if !q.Require(text(record["type"]) == "session" && validUUID(text(record["id"])) &&
				strings.HasPrefix(cwd, "/") && !slices.Contains(strings.Split(cwd, "/"), "..") &&
				(version == json.Number("2") || version == json.Number("3")), 422, "Unknown Pi session format") {
				return nil
			}
			headerSeen = true
			continue
		}
		id, kind := text(record["id"]), text(record["type"])
		parentValue, hasParent := record["parentId"]
		parent, parentIsString := parentValue.(string)
		_, duplicate := entries[id]
		_, parentExists := entries[parent]
		if !q.Require(id != "" && kind != "" && kind != "session" && !duplicate &&
			hasParent && (parentValue == nil || parentIsString && parentExists), 422, "Invalid Pi session tree") {
			return nil
		}
		node := entry{parent: parent}
		if includeMessages && kind == "message" {
			message := object(record["message"])
			role := text(message["role"])
			if role == "user" || role == "assistant" {
				node.message = SessionMessage{role, trim(contentText(message["content"]))}
			}
		}
		entries[id] = node
		leaf = id
	}
	if !q.Require(headerSeen, 422, "Missing Pi session header") || !includeMessages {
		return nil
	}
	branch := []SessionMessage{}
	for id := leaf; id != ""; {
		node := entries[id]
		if node.message.Text != "" {
			branch = append(branch, node.message)
		}
		id = node.parent
	}
	slices.Reverse(branch)
	return branch
}

// serde_json requires valid Unicode and finite numbers, and rejects a 128th
// nested object or array. Check these before decoding with Go's looser decoder.
func piRecordFitsDesktop(line []byte) bool {
	decoder := jsontext.NewDecoder(bytes.NewReader(line), jsontext.AllowDuplicateNames(true))
	for {
		token, err := decoder.ReadToken()
		if err != nil {
			return err == io.EOF
		}
		if decoder.StackDepth() > 127 {
			return false
		}
		if token.Kind() == jsontext.KindNumber {
			if _, err := json.Number(token.String()).Float64(); err != nil {
				return false
			}
		}
	}
}
