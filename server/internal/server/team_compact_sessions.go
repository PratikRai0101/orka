package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"encoding/json"
	"io"
	"net/http"
	"strings"
)

const (
	teamSessionBlobsPath = privateCloudPrefix + "team-session-blobs"
	teamSessionFilePath  = "transcript.json.gz"
	teamSessionMaxGzip   = privateCloudMaxBytes + 1024*1024
)

type teamCompactSessionKey struct{}

func teamCompactSessionContext(ctx context.Context) context.Context {
	return context.WithValue(ctx, teamCompactSessionKey{}, true)
}

type teamSessionUpload struct {
	ProjectID          string          `json:"projectId"`
	SourceID           *string         `json:"sourceId"`
	ResourceID         string          `json:"resourceId"`
	RequestID          string          `json:"requestId"`
	DeviceID           string          `json:"deviceId"`
	Title              string          `json:"title"`
	ContentEncoding    string          `json:"contentEncoding"`
	Content            json.RawMessage `json:"content"`
	ToolDetailsConsent string          `json:"toolDetailsConsent"`
}

func validatedTeamSessionUpload(raw []byte) (teamSessionUpload, cloudTranscript, []byte, error) {
	var upload teamSessionUpload
	if !decodeStrictJSON(raw, &upload) || !validUUID(upload.ProjectID) ||
		!validUUID(upload.ResourceID) || !validUUID(upload.RequestID) || !validUUID(upload.DeviceID) ||
		(upload.SourceID != nil && !validUUID(*upload.SourceID)) || trim(upload.Title) == "" ||
		strings.ContainsRune(upload.Title, 0) || jsLength(upload.Title) > 256 {
		return upload, cloudTranscript{}, nil, bad("Invalid team session upload")
	}
	plain := []byte(upload.Content)
	var compressed []byte
	switch upload.ContentEncoding {
	case "":
		if len(plain) > privateCloudMaxBytes {
			return upload, cloudTranscript{}, nil, &HTTPError{Status: 413, Message: "Session exceeds size limit"}
		}
	case privateCloudEncoding:
		var encoded string
		if !decodeStrictJSON(upload.Content, &encoded) || len(encoded) > base64.StdEncoding.EncodedLen(teamSessionMaxGzip) {
			return upload, cloudTranscript{}, nil, bad("Invalid compressed team session")
		}
		var err error
		compressed, err = base64.StdEncoding.Strict().DecodeString(encoded)
		if err != nil || len(compressed) > teamSessionMaxGzip {
			return upload, cloudTranscript{}, nil, bad("Invalid compressed team session")
		}
		plain, err = decodeCloudGzip(compressed, privateCloudMaxBytes)
		if err != nil || !teamSessionJSONHasUniqueFields(plain) {
			return upload, cloudTranscript{}, nil, bad("Invalid compressed team session")
		}
	default:
		return upload, cloudTranscript{}, nil, bad("Unsupported team session compression")
	}
	transcript, err := validateCloudTranscript(plain, upload.Title)
	if err != nil {
		return upload, cloudTranscript{}, nil, requestError(err)
	}
	if upload.ToolDetailsConsent != "" && (upload.ToolDetailsConsent != "selected" || !transcript.IncludeToolCalls) {
		return upload, cloudTranscript{}, nil, bad("Invalid session tool details consent")
	}
	if compressed == nil {
		plain = jsonBytes(transcript)
		if len(plain) > privateCloudMaxBytes {
			return upload, cloudTranscript{}, nil, &HTTPError{Status: 413, Message: "Session exceeds size limit"}
		}
		compressed, err = encodePrivateCloudContent(plain)
	}
	return upload, transcript, compressed, err
}

// A compressed upload is retained byte-for-byte. Reject duplicate and alias
// keys so typed validation cannot disregard an earlier copy of a field.
func teamSessionJSONHasUniqueFields(plain []byte) bool {
	decoder := json.NewDecoder(bytes.NewReader(plain))
	decoder.UseNumber()
	var readValue func(int) bool
	readValue = func(depth int) bool {
		if depth > 8 {
			return false
		}
		token, err := decoder.Token()
		if err != nil {
			return false
		}
		switch token {
		case json.Delim('{'):
			names := map[string]bool{}
			for decoder.More() {
				key, err := decoder.Token()
				name, ok := key.(string)
				if err != nil || !ok || names[name] || !includes([]string{
					"format", "provider", "turns", "includeToolCalls", "files", "role", "text", "tools", "name", "input", "output", "isError",
				}, name) {
					return false
				}
				names[name] = true
				if !readValue(depth + 1) {
					return false
				}
			}
			end, err := decoder.Token()
			return err == nil && end == json.Delim('}')
		case json.Delim('['):
			for decoder.More() {
				if !readValue(depth + 1) {
					return false
				}
			}
			end, err := decoder.Token()
			return err == nil && end == json.Delim(']')
		default:
			return true
		}
	}
	if !readValue(0) {
		return false
	}
	_, err := decoder.Token()
	return err == io.EOF
}

func (a *API) stageTeamSession(w http.ResponseWriter, r *http.Request, user string) (any, error) {
	raw, err := readBytes(w, r, int64(base64.StdEncoding.EncodedLen(teamSessionMaxGzip))+4096)
	if err != nil {
		return nil, err
	}
	upload, transcript, compressed, err := validatedTeamSessionUpload(raw)
	if err != nil {
		return nil, err
	}
	return a.Store.transaction(r.Context(), func(q *Queries) any {
		return a.Store.storeTeamSessionUpload(q, user, upload, transcript, compressed)
	})
}

func (s *Store) storeTeamSessionUpload(q *Queries, user string, upload teamSessionUpload, transcript cloudTranscript, compressed []byte) Object {
	q.One("select id from orka.projects where id=$1 for update", upload.ProjectID)
	s.member(q, user, upload.ProjectID)
	s.checkDevice(q, user, upload.DeviceID)
	var source any
	if upload.SourceID != nil {
		source = *upload.SourceID
	}
	if !s.requireActiveSource(q, upload.ProjectID, source) {
		return nil
	}
	existing := s.resource(q, upload.ProjectID, upload.ResourceID)
	if flag(existing["deleted"]) && !allowDeletedResourceChange(q, upload.ProjectID, upload.ResourceID, false) {
		return nil
	}
	target := existing
	if existing == nil {
		target = Object{"resourceId": upload.ResourceID, "kind": "session", "source": transcript.Provider, "sourceId": source}
	} else if !q.Require(existing["kind"] == "session" && existing["sourceId"] == source && existing["source"] == transcript.Provider &&
		existing["owner"] == user, 403, "Only the original session owner can stage this update") {
		return nil
	}
	s.requireAccess(q, user, upload.ProjectID, target, "suggest", existing == nil)
	needsPreference := transcript.IncludeToolCalls && upload.ToolDetailsConsent != "selected"
	if needsPreference && !q.RequireCode(accountIncludesSessionTools(q, user, true), 409, "session_tools_disabled",
		"Enable session tool details or share the readable transcript without them") {
		return nil
	}
	wantHash := bytesHash(compressed)
	prior := q.One(`select device_id, resource_id, source_id, provider, title, hash, requires_global_opt_in from orka.team_session_blob_intents
		where project_id=$1 and author=$2 and request_id=$3`, upload.ProjectID, user, upload.RequestID)
	if prior != nil && !q.Require(prior["device_id"] == upload.DeviceID && prior["resource_id"] == upload.ResourceID &&
		prior["source_id"] == source && prior["provider"] == transcript.Provider && prior["title"] == upload.Title &&
		prior["hash"] == wantHash && prior["requires_global_opt_in"] == needsPreference, 409, "Retry ID reused with different session content") {
		return nil
	}
	hash := s.putBlob(q, upload.ProjectID, compressed)
	q.Exec(`insert into orka.blobs(project_id,hash,size) values($1,$2,$3)
		on conflict(project_id,hash) do update set created_at=now()`, upload.ProjectID, hash, len(compressed))
	q.Exec("insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing", upload.ProjectID, hash, user)
	q.Exec("insert into orka.session_blob_candidates values($1,$2) on conflict do nothing", upload.ProjectID, hash)
	q.Exec(`insert into orka.team_session_blob_intents(project_id,author,request_id,device_id,resource_id,source_id,provider,title,hash,requires_global_opt_in)
		values($1,$2,$3,$4,$5,$6,$7,$8,$9,$10) on conflict do nothing`,
		upload.ProjectID, user, upload.RequestID, upload.DeviceID, upload.ResourceID, source, transcript.Provider, upload.Title, hash, needsPreference)
	return Object{"sessionFormat": cloudTranscriptFormat, "file": Object{"path": teamSessionFilePath, "hash": hash, "size": len(compressed), "executable": false}}
}

// validateTeamSessionPublication refuses a session the team may not hold. A
// native session carries tool calls, so it is refused while readable sessions
// are required, and never replaces a readable one. review is set when a
// reviewer approves a suggestion, which can predate readable sessions.
func (s *Store) validateTeamSessionPublication(q *Queries, user string, input, existing, incoming Object, review bool) bool {
	if incoming["kind"] != "session" || flag(incoming["deleted"]) {
		return q.Err() == nil
	}
	enabled, _ := q.ctx.Value(teamCompactSessionKey{}).(bool)
	if incoming["sessionFormat"] != cloudTranscriptFormat {
		message := "Update Orka to share a readable session update"
		if review {
			message = "This session was suggested before readable sessions were required, so it includes tool calls. Reject it and ask its author to share it again from a current version of Orka."
		}
		return q.Require(!enabled && existing["sessionFormat"] != cloudTranscriptFormat, 409, message)
	}
	if !q.Require(enabled, 409, "Readable team session uploads are disabled") {
		return false
	}
	files := array(incoming["files"])
	if !q.Require(len(files) == 1, 400, "Invalid team session manifest") {
		return false
	}
	want := object(files[0])
	intent := q.One(`select device_id,resource_id,source_id,provider,title,hash,requires_global_opt_in from orka.team_session_blob_intents
		where project_id=$1 and author=$2 and request_id=$3`, input["projectId"], user, input["id"])
	if !q.Require(intent != nil && intent["device_id"] == input["deviceId"] && intent["resource_id"] == incoming["resourceId"] &&
		intent["source_id"] == incoming["sourceId"] && intent["provider"] == incoming["source"] &&
		intent["title"] == incoming["title"] && intent["hash"] == want["hash"] && want["path"] == teamSessionFilePath,
		409, "Stage the exact session snapshot for this publication") {
		return false
	}
	return !flag(intent["requires_global_opt_in"]) || q.RequireCode(accountIncludesSessionTools(q, user, true), 409,
		"session_tools_disabled", "Enable session tool details or share the readable transcript without them")
}

func (s *Store) readTeamSessionTranscript(q *Queries, resource Object) *cloudTranscript {
	if q.err != nil {
		return nil
	}
	transcript, problem, err := s.decodeTeamSessionTranscript(text(resource["projectId"]), resource)
	if !q.Check(err) || !q.Require(problem == "", 422, problem) {
		return nil
	}
	return transcript
}

// decodeTeamSessionTranscript reads a readable team session. It returns why the
// session can't be read instead of failing the request, so a caller that only
// compares sessions can carry on.
func (s *Store) decodeTeamSessionTranscript(project string, resource Object) (*cloudTranscript, string, error) {
	files := array(resource["files"])
	if len(files) != 1 || field(files[0], "path") != teamSessionFilePath {
		return nil, "Invalid readable session manifest", nil
	}
	file := object(files[0])
	size := number(file["size"])
	if size <= 0 || size > teamSessionMaxGzip {
		return nil, "Invalid readable session size", nil
	}
	compressed, err := s.Blobs.Read(project, text(file["hash"]))
	if err != nil {
		return nil, "", err
	}
	if int64(len(compressed)) != size {
		return nil, "Invalid readable session size", nil
	}
	plain, err := decodeCloudGzip(compressed, privateCloudMaxBytes)
	var transcript cloudTranscript
	if err != nil || !decodeStrictJSON(plain, &transcript) || transcript.Format != cloudTranscriptFormat ||
		transcript.Provider != resource["source"] {
		return nil, "Invalid readable session transcript", nil
	}
	return &transcript, "", nil
}

func (s *Store) readTeamSessionMessages(q *Queries, resource Object) []SessionMessage {
	transcript := s.readTeamSessionTranscript(q, resource)
	if transcript == nil {
		return nil
	}
	return teamSessionMessages(*transcript)
}

func teamSessionMessages(transcript cloudTranscript) []SessionMessage {
	messages := make([]SessionMessage, 0, len(transcript.Turns))
	for _, turn := range transcript.Turns {
		if trim(turn.Text) != "" {
			messages = append(messages, SessionMessage{Role: turn.Role, Text: turn.Text})
		}
	}
	return messages
}
