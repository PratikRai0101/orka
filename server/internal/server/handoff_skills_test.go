package server

import (
	"archive/zip"
	"bytes"
	"errors"
	"fmt"
	"io/fs"
	"slices"
	"strings"
	"testing"
)

func handoffTestSkill(slug string, files ...Object) Object {
	return Object{"slug": slug, "title": "Review workflow", "files": files}
}

func TestHandoffSkillPayloadCompatibility(t *testing.T) {
	input := handoffTestInput()
	const legacy = `{"title":"Test handoff","source":"pi","handoffNote":"","includeToolCalls":false,"memories":[],"turns":[{"role":"user","text":"Continue the work."}]}`
	var stored handoffPayload
	if !decodeStrictJSON([]byte(legacy), &stored) || len(stored.Skills) != 0 {
		t.Fatal("existing handoff did not decode as a snapshot without skills")
	}
	for _, emptyArray := range []bool{false, true} {
		if emptyArray {
			input["skills"] = []Object{}
		}
		_, _, encoded, err := parseHandoffCreate(jsonBytes(input))
		if err != nil || string(encoded) != legacy {
			t.Fatalf("requests without skills must keep the stored bytes for retries, got %s (%v)", encoded, err)
		}
	}
}

func TestHandoffSkillValidation(t *testing.T) {
	entry := Object{"path": "SKILL.md", "content": "Review the relevant changes."}
	for _, tc := range []struct {
		name   string
		slug   string
		files  []Object
		status int
	}{
		{"safe paths", "review", []Object{entry, {"path": "references/quality.md", "content": "API_KEY=[REDACTED]\n"}}, 0},
		{"missing entry file", "review", []Object{{"path": "nested/SKILL.md", "content": "Text"}}, 400},
		{"relative traversal", "review", []Object{entry, {"path": "../outside.md", "content": "Text"}}, 400},
		{"absolute path", "review", []Object{entry, {"path": "/absolute.md", "content": "Text"}}, 400},
		{"Windows device", "review", []Object{entry, {"path": "refs/CON.md", "content": "Text"}}, 400},
		{"case collision", "review", []Object{entry, {"path": "skill.md", "content": "Text"}}, 400},
		{"file directory collision", "review", []Object{entry, {"path": "refs/a.md", "content": "Text"}, {"path": "REFS", "content": "Text"}}, 400},
		{"ENV file", "review", []Object{entry, {"path": "nested/.ENV.local", "content": "Text"}}, 400},
		{"content NUL", "review", []Object{entry, {"path": "content.txt", "content": "before\x00after"}}, 400},
		{"content byte limit", "review", []Object{entry, {"path": "notes.txt", "content": strings.Repeat("é", handoffSkillFileLimit/2+1)}}, 400},
		{"secret content", "review", []Object{entry, {"path": "notes.txt", "content": "API_KEY=fixture"}}, 422},
		{"secret path", "review", []Object{entry, {"path": "refs/ghp_" + strings.Repeat("A", 20) + ".md", "content": "Text"}}, 422},
		{"secret formed by slug normalization", "SK-" + strings.Repeat("A", 20), []Object{entry}, 422},
	} {
		t.Run(tc.name, func(t *testing.T) {
			input := handoffTestInput()
			input["skills"] = []Object{handoffTestSkill(tc.slug, tc.files...)}
			_, _, _, err := parseHandoffCreate(jsonBytes(input))
			if tc.status == 0 && err == nil {
				return
			}
			var failure *HTTPError
			if !errors.As(err, &failure) || failure.Status != tc.status || (tc.status == 422 && failure.Code != "HANDOFF_SECRET") {
				t.Fatalf("want status %d, got %v", tc.status, err)
			}
		})
	}
}

func TestHandoffSkillFilesPostgres(t *testing.T) {
	s := handoffTestStore(t)
	owner := newID()
	api := handoffTestAPI(t, s, owner)
	input := handoffTestInput()
	const skillText = "Open references/checklist.md for the review checklist."
	const checklist = "# Review checklist\n- Confirm the imported data.\n"
	input["skills"] = []Object{
		handoffTestSkill("Review workflow", Object{"path": "SKILL.md", "content": skillText}, Object{"path": "references/checklist.md", "content": checklist}),
		handoffTestSkill("review-workflow", Object{"path": "SKILL.md", "content": "A second workflow"}),
	}
	created := expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 201)
	// Identical attachments retain the request ID semantics, including URL rotation.
	retry := expectHandoffResponse(t, handoffTestRequest(api, "POST", handoffsPath, owner, jsonBytes(input)), 200)
	if retry["id"] != created["id"] || retry["url"] == created["url"] || retry["expiresAt"] != created["expiresAt"] {
		t.Fatal("retry did not preserve the handoff and rotate its URL")
	}
	pageURL := text(retry["url"])
	token := strings.TrimPrefix(pageURL, handoffTestDashboard+"/handoff/")
	const first = "skills/review-workflow/SKILL.md"
	const second = "skills/review-workflow-2/SKILL.md"
	const support = "skills/review-workflow/references/checklist.md"
	public := func(path string) string { return dashboardBridgePrefix + path + "&token=" + token }
	view := expectHandoffResponse(t, handoffTestRequest(api, "GET", public(handoffPublicPath+"?view=prompt"), "", nil), 200)
	prompt := text(view["handoffPrompt"])
	if number(view["skillCount"]) != 2 || !strings.Contains(prompt, first) || !strings.Contains(prompt, second) ||
		strings.Contains(prompt, skillText) || strings.Contains(prompt, checklist) || !strings.Contains(prompt, pageURL) {
		t.Fatalf("unexpected skill references in compact prompt: %s", prompt)
	}
	legacy := expectHandoffResponse(t, handoffTestRequest(api, "GET", public(handoffPublicPath+"?view=legacy"), "", nil), 200)
	if _, present := legacy["skills"]; present {
		t.Fatal("legacy viewer receives extra skill bodies outside the archive")
	}
	md := handoffTestRequest(api, "GET", public(handoffDownloadPath+"?format=md"), "", nil)
	if md.Code != 200 || md.Body.String() != prompt {
		t.Fatalf("Markdown download differs from prompt view: HTTP %d", md.Code)
	}
	w := handoffTestRequest(api, "GET", public(handoffDownloadPath+"?format=zip"), "", nil)
	if w.Code != 200 {
		t.Fatalf("ZIP download status %d: %s", w.Code, w.Body.String())
	}
	reader, err := zip.NewReader(bytes.NewReader(w.Body.Bytes()), int64(w.Body.Len()))
	if err != nil {
		t.Fatal(err)
	}
	var names []string
	for _, f := range reader.File {
		names = append(names, f.Name)
		if f.Mode()&0111 != 0 {
			t.Errorf("unexpected executable mode for %s", f.Name)
		}
	}
	if !slices.Equal(names, []string{"HANDOFF.md", "session.md", first, support, second, "manifest.json"}) {
		t.Fatalf("unexpected ZIP entries: %v", names)
	}
	for path, want := range map[string]string{"HANDOFF.md": prompt, first: skillText, support: checklist, second: "A second workflow"} {
		content, err := fs.ReadFile(reader, path)
		if err != nil || string(content) != want {
			t.Fatalf("%s content = %q (%v)", path, content, err)
		}
	}
	manifest, err := fs.ReadFile(reader, "manifest.json")
	if err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{first, support, second} {
		if !bytes.Contains(manifest, []byte(fmt.Sprintf("%q", path))) {
			t.Fatalf("skill entry %s is missing from manifest: %s", path, manifest)
		}
	}
}
