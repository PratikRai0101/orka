package server

import (
	"archive/zip"
	"bytes"
	"mime"
	"net/http"
	"path"
	"strconv"
	"strings"

	"golang.org/x/text/cases"
	"golang.org/x/text/unicode/norm"
)

const artifactDownloadPath = "/v2/artifacts/download"

var artifactZIPFold = cases.Fold()

func (s *Store) serveArtifactDownload(w http.ResponseWriter, r *http.Request, user string) (bool, error) {
	if r.Method != http.MethodGet {
		return false, artifactUnavailable()
	}
	params := r.URL.Query()
	project, id := params.Get("projectId"), params.Get("resourceId")
	if !validUUID(project) || !validUUID(id) {
		return false, artifactUnavailable()
	}
	revision, err := strconv.ParseInt(params.Get("revision"), 10, 64)
	if err != nil || revision < 1 || revision > 9007199254740991 {
		return false, bad("Invalid artifact revision")
	}

	var body []byte
	var filename string
	contentType := "text/markdown; charset=utf-8"
	_, err = s.transaction(r.Context(), func(q *Queries) any {
		resource := s.artifactForMember(q, user, project, id, false)
		if resource == nil || !q.Require(number(resource["revision"]) == revision, http.StatusConflict, "Artifact changed. Reopen it to download the latest version.") {
			return nil
		}
		kind, title := text(resource["kind"]), text(resource["title"])
		if kind == "skill" {
			filename = artifactFilename(text(resource["logicalPath"]), kind) + ".zip"
			contentType = "application/zip"
			body = s.artifactSkillZIP(q, resource)
			return nil
		}
		filename = artifactFilename(title, kind) + ".md"
		if kind == "session" {
			messages := s.artifactSessionMessages(q, resource)
			if q.err == nil {
				body = sessionArtifactMarkdown(title, messages)
			}
		} else {
			body = []byte(text(s.artifactContent(q, resource)["text"]))
		}
		return nil
	})
	if err != nil {
		return false, err
	}

	w.Header().Set("Content-Type", contentType)
	w.Header().Set("Content-Disposition", mime.FormatMediaType("attachment", map[string]string{"filename": filename}))
	w.Header().Set("Content-Length", strconv.Itoa(len(body)))
	written, writeErr := w.Write(body)
	return writeErr == nil && written == len(body), nil
}

func artifactFilename(name, fallback string) string {
	words := strings.FieldsFunc(strings.ToLower(name), func(r rune) bool {
		return (r < 'a' || r > 'z') && (r < '0' || r > '9')
	})
	stem := strings.Join(words, "-")
	if len(stem) > 80 {
		stem = strings.TrimRight(stem[:80], "-")
	}
	if stem == "" {
		return fallback
	}
	if windowsDeviceName(stem) {
		return stem + "-" + fallback
	}
	return stem
}

func windowsDeviceName(name string) bool {
	stem, _, _ := strings.Cut(strings.ToUpper(name), ".")
	switch stem {
	case "CON", "PRN", "AUX", "NUL", "CONIN$", "CONOUT$":
		return true
	}
	suffix, ok := strings.CutPrefix(stem, "COM")
	if !ok {
		suffix, ok = strings.CutPrefix(stem, "LPT")
	}
	return ok && len([]rune(suffix)) == 1 && strings.Contains("123456789¹²³", suffix)
}

// ZIP files may be extracted on Windows, where colons and trailing dots or
// spaces have special meanings and case variants can resolve to one file.
func addArtifactZIPPath(paths map[string]bool, name string) bool {
	if !safePath(name, false) || jsLength(name) > 1024 || strings.ContainsAny(name, `:<>"|?*`) {
		return false
	}
	for _, part := range strings.Split(name, "/") {
		if strings.TrimRight(part, " .") != part || windowsDeviceName(part) {
			return false
		}
	}
	key := norm.NFC.String(artifactZIPFold.String(norm.NFD.String(name)))
	if _, exists := paths[key]; exists {
		return false
	}
	paths[key] = true
	for parent := path.Dir(key); parent != "."; parent = path.Dir(parent) {
		if paths[parent] {
			return false
		}
		paths[parent] = false
	}
	return true
}

// artifactSkillZIP packages a skill's files, without operating-system
// metadata, with their executable permissions.
func (s *Store) artifactSkillZIP(q *Queries, resource Object) []byte {
	files := array(resource["files"])
	if !q.Require(len(files) <= 200 && validateResource(resource) == nil, http.StatusUnprocessableEntity, "Skill package is invalid") {
		return nil
	}
	var body bytes.Buffer
	archive := zip.NewWriter(&body)
	paths := make(map[string]bool, len(files))
	for _, manifest := range withoutOSMetadata(files) {
		name := text(field(manifest, "path"))
		size := number(field(manifest, "size"))
		if !q.Require(size >= 0 && addArtifactZIPPath(paths, name), http.StatusUnprocessableEntity, "Skill package has an unsafe file path") {
			return nil
		}
		data := s.readBlob(q, text(resource["projectId"]), text(field(manifest, "hash")))
		if !q.Require(int64(len(data)) == size, http.StatusUnprocessableEntity, "Skill file size changed") {
			return nil
		}
		entry := zip.FileHeader{Name: name, Method: zip.Deflate}
		entry.SetMode(0o644)
		if flag(field(manifest, "executable")) {
			entry.SetMode(0o755)
		}
		out, err := archive.CreateHeader(&entry)
		if !q.Check(err) {
			return nil
		}
		if _, err := out.Write(data); !q.Check(err) {
			return nil
		}
	}
	if !q.Check(archive.Close()) {
		return nil
	}
	return body.Bytes()
}

func sessionArtifactMarkdown(title string, messages []SessionMessage) []byte {
	var out bytes.Buffer
	out.WriteString("# " + strings.Join(strings.Fields(title), " ") + "\n")
	for _, message := range messages {
		role := "Assistant"
		if message.Role == "user" {
			role = "User"
		}
		text := strings.ReplaceAll(strings.ReplaceAll(message.Text, "\r\n", "\n"), "\r", "\n")
		out.WriteString("\n## " + role + "\n\n")
		// Each turn is its own Markdown container, so unfinished code fences
		// and other blocks in one message cannot absorb the next role heading.
		// Input is bounded by the reader, and quoting adds two bytes per line.
		for line := range strings.SplitSeq(text, "\n") {
			out.WriteString("> ")
			out.WriteString(line)
			out.WriteByte('\n')
		}
	}
	return out.Bytes()
}
