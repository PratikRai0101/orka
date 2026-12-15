package server

import (
	"net/http"
	"reflect"
	"strings"
	"testing"
)

func readNativeTestSession(t *testing.T, source string, records []string) ([]SessionMessage, error) {
	t.Helper()
	const project = "12345678-1234-4123-8123-123456789012"
	data := []byte(strings.Join(records, "\n") + "\n")
	store := &Store{Blobs: &Blobs{Root: t.TempDir()}}
	hash, err := store.Blobs.Put(project, data)
	if err != nil {
		t.Fatal(err)
	}
	q := &Queries{}
	got := store.readSession(q, Object{"kind": "session", "source": source, "projectId": project,
		"files": []Object{{"path": "session.jsonl", "hash": hash, "size": len(data)}}})
	return got, q.Err()
}

func checkNativeTestSession(t *testing.T, source string, records []string, want []SessionMessage) {
	t.Helper()
	got, err := readNativeTestSession(t, source, records)
	if want == nil {
		if e, ok := err.(*HTTPError); !ok || e.Status != 422 || got != nil {
			t.Fatalf("invalid history accepted: %v, %v", got, err)
		}
	} else if err != nil || !reflect.DeepEqual(got, want) {
		t.Fatalf("got %v, %v; want %v", got, err, want)
	}
}

func TestReadOpenCodeSessionShowsPromptsAndReplies(t *testing.T) {
	const header = `{"type":"opencode.session","version":1,"id":"ses_dfae584a6ffeeEcWZiZ8nx1utc","cwd":"/project","info":{"id":"ses_dfae584a6ffeeEcWZiZ8nx1utc","title":"Fix","location":{"directory":"/project"}}}`
	const prompt = `{"type":"opencode.message","message":{"id":"msg_1","type":"user","text":"Start here","time":{"created":1}}}`
	const reply = `{"type":"opencode.message","message":{"id":"msg_2","type":"assistant","content":[{"type":"reasoning","text":"not shown"},{"type":"text","text":"First"},{"type":"tool","name":"read","state":{"status":"completed"}},{"type":"text","text":"Second"}]}}`
	const synthetic = `{"type":"opencode.message","message":{"id":"msg_3","type":"synthetic","text":"not shown"}}`
	const system = `{"type":"opencode.message","message":{"id":"msg_4","type":"system","text":"not shown"}}`
	const idle = `{"type":"opencode.message","message":{"id":"msg_5","type":"idle","outcome":"succeeded"}}`

	for _, tc := range []struct {
		name    string
		records []string
		want    []SessionMessage
	}{
		{"conversation", []string{header, synthetic, prompt, reply, system, idle}, []SessionMessage{{"user", "Start here"}, {"assistant", "First\n\nSecond"}}},
		{"header only", []string{header}, []SessionMessage{}},
		{"unknown version", []string{strings.Replace(header, `"version":1`, `"version":2`, 1), prompt}, nil},
		{"invalid session id", []string{strings.ReplaceAll(header, "ses_dfae584a6ffeeEcWZiZ8nx1utc", "../x"), prompt}, nil},
		{"relative directory", []string{strings.ReplaceAll(header, `"/project"`, `"project"`), prompt}, nil},
		{"noncanonical directory", []string{strings.ReplaceAll(header, `"/project"`, `"/project/.."`), prompt}, nil},
		{"info for another session", []string{strings.Replace(header, `"info":{"id":"ses_dfae584a6ffeeEcWZiZ8nx1utc"`, `"info":{"id":"ses_other"`, 1), prompt}, nil},
		{"info in another directory", []string{strings.Replace(header, `"location":{"directory":"/project"}`, `"location":{"directory":"/other"}`, 1), prompt}, nil},
		{"pi header", []string{strings.Replace(header, `"opencode.session"`, `"session"`, 1), prompt}, nil},
		{"missing header", []string{prompt}, nil},
		{"invalid user text", []string{header, strings.Replace(prompt, `"Start here"`, "42", 1)}, nil},
		{"invalid assistant content", []string{header, `{"type":"opencode.message","message":{"id":"msg_2","type":"assistant","content":false}}`}, nil},
		{"duplicate message", []string{header, prompt, prompt}, nil},
		{"message without type", []string{header, `{"type":"opencode.message","message":{"id":"msg_9"}}`}, nil},
		{"unknown record", []string{header, `{"type":"message","message":{"id":"msg_9","type":"user"}}`}, nil},
		{"invalid record", []string{header, "null"}, nil},
		{"unpaired surrogate", []string{header, strings.Replace(prompt, "Start here", `\ud83d`, 1)}, nil},
	} {
		t.Run(tc.name, func(t *testing.T) { checkNativeTestSession(t, "opencode", tc.records, tc.want) })
	}
}

func TestReadAntigravityConversationShowsInputsAndReplies(t *testing.T) {
	const header = `{"type":"antigravity.conversation","version":1,"id":"aaa64c4e-2924-4033-a771-ed85a1914824","cwd":"/project","surface":"app","title":"Locator"}`
	const prompt = `{"type":"antigravity.step","index":0,"stepType":14,"role":"user","text":"Build it"}`
	const tool = `{"type":"antigravity.step","index":3,"stepType":8,"role":"tool","tool":{"name":"view_file","arguments":"{}"}}`
	const reply = `{"type":"antigravity.step","index":4,"stepType":15,"role":"assistant","text":"Done","thinking":"not shown"}`

	for _, tc := range []struct {
		name    string
		records []string
		want    []SessionMessage
	}{
		{"conversation", []string{header, prompt, tool, reply}, []SessionMessage{{"user", "Build it"}, {"assistant", "Done"}}},
		{"cli surface", []string{strings.Replace(header, `"app"`, `"cli"`, 1), prompt}, []SessionMessage{{"user", "Build it"}}},
		{"unknown surface", []string{strings.Replace(header, `"app"`, `"web"`, 1), prompt}, nil},
		{"unknown version", []string{strings.Replace(header, `"version":1`, `"version":2`, 1), prompt}, nil},
		{"invalid id", []string{strings.Replace(header, "aaa64c4e-2924-4033-a771-ed85a1914824", "x", 1), prompt}, nil},
		{"relative workspace", []string{strings.Replace(header, `"/project"`, `"project"`, 1), prompt}, nil},
		{"pi header", []string{strings.Replace(header, `"antigravity.conversation"`, `"session"`, 1), prompt}, nil},
		{"missing header", []string{prompt}, nil},
		{"invalid user text", []string{header, strings.Replace(prompt, `"Build it"`, "42", 1)}, nil},
		{"repeated step", []string{header, prompt, prompt}, nil},
		{"steps out of order", []string{header, reply, prompt}, nil},
		{"fractional step", []string{header, strings.Replace(prompt, `"index":0`, `"index":0.5`, 1)}, nil},
		{"unknown role", []string{header, strings.Replace(prompt, `"user"`, `"system"`, 1)}, nil},
	} {
		t.Run(tc.name, func(t *testing.T) { checkNativeTestSession(t, "antigravity", tc.records, tc.want) })
	}
}

func TestNativeSnapshotCopiesUseTheirSourcePath(t *testing.T) {
	const id = "12345678-1234-4123-8123-123456789012"
	for source, want := range map[string]string{"pi": "pi/" + id, "opencode": "opencode/" + id, "antigravity": "antigravity/" + id, "claude": "copies/" + id, "codex": "copies/" + id} {
		if got := sessionCopyPath(Object{"source": source}, id); got != want {
			t.Fatalf("%s copy path = %q, want %q", source, got, want)
		}
	}
	if !validNativeSnapshotPath("pi", "copies/"+id, id) || validNativeSnapshotPath("opencode", "copies/"+id, id) || validNativeSnapshotPath("antigravity", "pi/x", id) {
		t.Fatal("native snapshot paths are not scoped to their source")
	}
}

func TestNativeSourcesShareSessionsAndPlansOnly(t *testing.T) {
	const id = "12345678-1234-4123-8123-123456789012"
	file := func(path string, size int, executable bool) Object {
		return Object{"path": path, "hash": strings.Repeat("a", 64), "size": size, "executable": executable}
	}
	content, snapshot := file("content.md", 12, false), file("session.jsonl", 12, false)
	for _, source := range nativeSnapshotSources {
		resource := func(kind, path string, files ...any) Object {
			return Object{"resourceId": id, "kind": kind, "source": source, "logicalPath": path, "title": "Fixture", "files": append([]any{}, files...), "deleted": len(files) == 0}
		}
		plan, session := source+"/plans/feature.md", source+"/"+id
		for _, tc := range []struct {
			name     string
			resource Object
			valid    bool
		}{
			{"plan", resource("plan", plan, content), true},
			{"plan with an uppercase extension", resource("plan", source+"/plans/FEATURE.MD", content), true},
			{"deleted plan", resource("plan", plan), true},
			{"session", resource("session", session, snapshot), true},
			{"deleted session", resource("session", session), true},
			{"plan under another source", resource("plan", "claude/plans/feature.md", content), false},
			{"plan without a Markdown path", resource("plan", source+"/plans/feature.txt", content), false},
			{"plan under the copy path", resource("plan", "copies/"+id, content), false},
			{"plan with an extra file", resource("plan", plan, content, file("notes.md", 12, false)), false},
			{"plan with another file name", resource("plan", plan, snapshot), false},
			{"executable plan", resource("plan", plan, file("content.md", 12, true)), false},
			{"oversized plan", resource("plan", plan, file("content.md", 1_000_001, false)), false},
			{"memory", resource("memory", source+"/memory.md", content), false},
			{"curated memory", merge(resource("memory", "knowledge/"+id+".md", content), Object{"memory": Object{"topic": "Runtime", "scope": "", "provider": source}}), false},
			{"skill", resource("skill", "tool", file("SKILL.md", 12, false)), false},
			{"session under another source", resource("session", "claude/"+id, snapshot), false},
			{"session with lineage", resource("session", session, snapshot, file("lineage/older.jsonl", 12, false)), false},
			{"executable session", resource("session", session, file("session.jsonl", 12, true)), false},
			{"session without a snapshot", resource("session", session, content), false},
		} {
			if _, err := ValidateContract("resourceInput", tc.resource); (err == nil) != tc.valid {
				t.Errorf("%s %s: got %v, want valid=%v", source, tc.name, err, tc.valid)
			}
		}
	}
}

func TestNativeSnapshotValidationLeavesPlansAsMarkdown(t *testing.T) {
	const project = "12345678-1234-4123-8123-123456789012"
	data := []byte("# Plan\n\nShip it.\n")
	store := &Store{Blobs: &Blobs{Root: t.TempDir()}}
	hash, err := store.Blobs.Put(project, data)
	if err != nil {
		t.Fatal(err)
	}
	for _, source := range nativeSnapshotSources {
		resource := func(kind, path string) Object {
			return Object{"kind": kind, "source": source, "files": []any{Object{"path": path, "hash": hash, "size": len(data), "executable": false}}}
		}
		if q := (&Queries{}); !store.validateNativeSnapshot(q, project, resource("plan", "content.md")) {
			t.Errorf("%s plan was decoded as a session: %v", source, q.Err())
		}
		q := &Queries{}
		accepted := store.validateNativeSnapshot(q, project, resource("session", "session.jsonl"))
		if e, ok := q.Err().(*HTTPError); accepted || !ok || e.Status != 422 {
			t.Errorf("%s session with Markdown bytes was accepted: %v", source, q.Err())
		}
	}
}

func TestAssistantPlansCapabilityPostgres(t *testing.T) {
	fixture := newTeamSessionFixture(t)
	editions := map[bool]map[string]string{
		false: {},
		true:  {"PUBLIC_URL": "https://api.orka.example", "RESEND_API_KEY": "fixture", "RESEND_FROM": "login@example.test", "SEND_EMAIL_HOOK_SECRET": "fixture"},
	}
	for managed, base := range editions {
		// The empty value stands for an unset variable.
		for value, advertised := range map[string]bool{"": false, "false": false, "1": false, "true": true} {
			env := cloneStrings(base)
			if value != "" {
				env["ORKA_ASSISTANT_PLANS"] = value
			}
			settings, err := SettingsFromEnv(env, managed)
			if err != nil {
				t.Fatal(err)
			}
			fixture.api.Settings = settings
			caps := fixture.request(t, http.MethodGet, "/v2/projects/capabilities", fixture.owner, nil, 200)
			plans, present := caps["assistantPlans"]
			if present != advertised || advertised && number(plans) != 1 || number(caps["assistantSources"]) != 1 {
				t.Errorf("%s ORKA_ASSISTANT_PLANS=%q: assistantPlans=%v assistantSources=%v", settings.Mode, value, plans, caps["assistantSources"])
			}
		}
	}
}
