package server

import (
	"archive/zip"
	"bytes"
	"context"
	"fmt"
	"io"
	"mime"
	"net/http"
	"net/http/httptest"
	"net/url"
	"os"
	"strings"
	"testing"
)

func TestArtifactRoutesRequireTheirOwnAuthorization(t *testing.T) {
	for _, tt := range []struct {
		name, mode, method, path, actor, key string
		status                               int
	}{
		{"catalog lacks bridge", "cloud", "GET", artifactsPath, newID(), "", 404},
		{"detail lacks bridge", "cloud", "GET", artifactDetailPath, newID(), "", 404},
		{"download lacks bridge", "cloud", "GET", artifactDownloadPath, newID(), "", 404},
		{"download rejects wrong bridge key", "cloud", "GET", dashboardBridgePrefix + artifactDownloadPath, newID(), "wrong", 404},
		{"download is disabled on self-hosted", "self-hosted", "GET", dashboardBridgePrefix + artifactDownloadPath, newID(), "trusted", 404},
		{"download needs a session even from dashboard", "cloud", "GET", dashboardBridgePrefix + artifactDownloadPath, "", "trusted", 401},
		{"download rejects non-GET requests", "cloud", "POST", dashboardBridgePrefix + artifactDownloadPath, newID(), "trusted", 404},
		{"public endpoint lacks bridge", "cloud", "GET", artifactPublicPath, "", "", 404},
		{"public endpoint rejects wrong key", "cloud", "GET", dashboardBridgePrefix + artifactPublicPath, "", "wrong", 404},
		{"public endpoint rejects malformed token", "cloud", "GET", dashboardBridgePrefix + artifactPublicPath + "?token=bad", "", "trusted", 404},
		{"catalog still needs a session", "cloud", "GET", dashboardBridgePrefix + artifactsPath, "", "trusted", 401},
		{"links are disabled on self-hosted", "self-hosted", "POST", artifactLinksPath, newID(), "", 404},
		{"links need a session even from dashboard", "cloud", "POST", dashboardBridgePrefix + artifactLinksPath, "", "trusted", 401},
	} {
		t.Run(tt.name, func(t *testing.T) {
			api := NewAPI(nil, AuthSettings{Mode: tt.mode, DashboardURL: "https://dashboard.example.test", dashboardKey: "trusted"}, "")
			api.Authenticate = func(context.Context, string) (string, error) {
				t.Fatal("request should be rejected before calling authentication")
				return "", nil
			}
			r := httptest.NewRequest(tt.method, tt.path, nil)
			r.Header.Set("X-Orka-Dashboard-Key", tt.key)
			if tt.actor != "" {
				r.Header.Set("Authorization", "Bearer "+tt.actor)
			}
			w := httptest.NewRecorder()
			api.ServeHTTP(w, r)
			if w.Code != tt.status || w.Header().Get("Cache-Control") != "no-store" || w.Header().Get("Referrer-Policy") != "no-referrer" {
				t.Fatalf("unexpected response %d: %s", w.Code, w.Body)
			}
		})
	}
}

type interruptedArtifactResponse struct{ *httptest.ResponseRecorder }

func (w interruptedArtifactResponse) Write([]byte) (int, error) {
	return 0, io.ErrClosedPipe
}

func TestArtifactLibraryPostgres(t *testing.T) {
	databaseURL := os.Getenv("ORKA_TEST_ARTIFACT_DATABASE_URL")
	if databaseURL == "" {
		t.Skip("requires the disposable API integration database")
	}
	store, err := Open(t.Context(), databaseURL, t.TempDir())
	if err != nil {
		t.Fatal(err)
	}
	defer store.Pool.Close()
	if err := store.Migrate(t.Context(), false); err != nil {
		t.Fatal(err)
	}
	owner, member, outsider := newID(), newID(), newID()
	dashboard := "https://dashboard.example.test"
	api := NewAPI(store, AuthSettings{Mode: "cloud", DashboardURL: dashboard, dashboardKey: "trusted"}, "")
	api.Authenticate = func(_ context.Context, actor string) (string, error) {
		if actor != owner && actor != member && actor != outsider {
			return "", &HTTPError{Status: 401, Message: "Sign in required"}
		}
		return actor, nil
	}
	type expectedUsage struct {
		event, actor string
		source       analyticsSource
	}
	checkUsage := func(t *testing.T, want ...expectedUsage) {
		t.Helper()
		if got := len(api.analytics.usageQueue); got != len(want) {
			t.Fatalf("queued %d analytics events, want %d", got, len(want))
		}
		for _, expected := range want {
			got := <-api.analytics.usageQueue
			if got.name != expected.event || got.source != expected.source ||
				got.distinctID != api.analytics.distinctID(expected.actor) || got.screen != "" || got.version != "" {
				t.Fatalf("unexpected analytics event for %s", expected.event)
			}
		}
	}
	run := func(fn func(*Queries)) {
		t.Helper()
		if _, err := store.transaction(t.Context(), func(q *Queries) any {
			fn(q)
			return nil
		}); err != nil {
			t.Fatal(err)
		}
	}
	serve := func(t *testing.T, status int, actor, path string, dashboardRequest bool, input Object) *httptest.ResponseRecorder {
		t.Helper()
		method := http.MethodGet
		if input != nil {
			method = http.MethodPost
		}
		if dashboardRequest {
			path = dashboardBridgePrefix + path
		}
		r := httptest.NewRequest(method, path, bytes.NewReader(jsonBytes(input)))
		if dashboardRequest {
			r.Header.Set("X-Orka-Dashboard-Key", "trusted")
		}
		if actor != "" {
			r.Header.Set("Authorization", "Bearer "+actor)
			r.Header.Set("X-Orka-Governance", "1")
		}
		w := httptest.NewRecorder()
		api.ServeHTTP(w, r)
		if w.Code != status {
			t.Fatalf("%s %s returned %d, expected %d: %s", method, path, w.Code, status, w.Body)
		}
		if w.Header().Get("Cache-Control") != "no-store" || w.Header().Get("Referrer-Policy") != "no-referrer" {
			t.Fatalf("missing private response headers: %v", w.Header())
		}
		return w
	}
	request := func(t *testing.T, status int, actor, path string, dashboardRequest bool, input Object) Object {
		t.Helper()
		w := serve(t, status, actor, path, dashboardRequest, input)
		decoded, err := decode(w.Body.Bytes())
		if err != nil {
			t.Fatal(err)
		}
		return object(decoded)
	}
	var project, other, isolated string
	source := newID()
	run(func(q *Queries) {
		project, _ = store.createProject(q, owner, "Workspace One", true, nil, nil, true)
		other, _ = store.createProject(q, owner, "Workspace Two", true, nil, nil, true)
		isolated, _ = store.createProject(q, outsider, "Outside Workspace", true, nil, nil, true)
		q.Exec("insert into orka.members values($1,$2,'member'),($3,$2,'member')", project, member, other)
		q.Exec("insert into orka.project_sources(project_id,id,name) values($1,$2,'Fixture source')", project, source)
		q.Exec("insert into orka.source_repositories(project_id,source_id,repository) values($1,$2,$3)", project, source, Object{"fullName": "team/repo"})
		q.Exec("insert into orka.env_profiles(user_id,label,email) values($1,'Skill Author','author@example.test')", member)
	})
	defer run(func(q *Queries) {
		q.Exec("delete from orka.projects where id=any($1::uuid[])", []string{project, other, isolated})
		q.Exec("delete from orka.env_profiles where user_id=$1", member)
	})

	var revision int
	put := func(q *Queries, project, author, kind, title, path, content string, extra Object) Object {
		revision++
		id := newID()
		files := []Object{}
		if path != "" {
			body := []byte(content)
			files = append(files, Object{"path": path, "hash": store.putBlob(q, project, body), "size": len(body)})
		}
		resource := merge(Object{
			"projectId": project, "resourceId": id, "owner": author, "title": title, "kind": kind,
			"source": "shared", "updatedAt": stamp(), "revision": revision, "deleted": false, "files": files,
		}, extra)
		q.Exec("insert into orka.resources values($1,$2,$3,$4)", project, id, revision, resource)
		return resource
	}
	var skill, otherSkill, hidden, plan, session, memory, deletedSkill Object
	run(func(q *Queries) {
		for i := range 50 {
			put(q, project, owner, "skill", fmt.Sprintf("Early %03d", i), "", "", nil)
		}
		for i := range 101 {
			r := put(q, project, owner, "skill", fmt.Sprintf("Hidden %03d", i), "", "", nil)
			q.Exec("insert into orka.resource_access values($1,$2,$3,$4)", project, r["resourceId"], member, Object{"mode": "hidden"})
			hidden = r
		}
		guide := []byte("# Deploy\nSteps")
		script := []byte("#!/bin/sh\nprintf 'ready\\n'\n")
		asset := []byte{0, 255, 42}
		// An older app uploaded operating-system metadata with the folder,
		// which the archive leaves out.
		finder := []byte("\x00\x00\x00\x01Bud1")
		skill = put(q, project, member, "skill", "Workspace Deployment", "", "", Object{
			"sourceId": source, "logicalPath": "workspace-deploy",
			"files": []Object{
				{"path": ".DS_Store", "hash": store.putBlob(q, project, finder), "size": len(finder)},
				{"path": "SKILL.md", "hash": store.putBlob(q, project, guide), "size": len(guide)},
				{"path": "__MACOSX/._SKILL.md", "hash": store.putBlob(q, project, finder), "size": len(finder)},
				{"path": "assets/Thumbs.db", "hash": store.putBlob(q, project, finder), "size": len(finder), "executable": true},
				{"path": "scripts/run.sh", "hash": store.putBlob(q, project, script), "size": len(script), "executable": true},
				{"path": "assets/re\u0301sume\u0301.bin", "hash": store.putBlob(q, project, asset), "size": len(asset)},
			},
		})
		otherSkill = put(q, other, owner, "skill", "Zig Workshop", "SKILL.md", "# Zig", nil)
		put(q, isolated, outsider, "skill", "Isolated skill", "SKILL.md", "Other project secret", nil)
		deletedSkill = put(q, project, member, "skill", "Unshared test", "", "", Object{"deleted": true})
		plan = put(q, project, owner, "plan", "Plan fixture", "content.md", "# Plan\nWork", nil)
		session = put(q, project, owner, "session", "Session fixture", "session.jsonl",
			`{"type":"user","sessionId":"fixture","message":{"content":"<environment_context>private-setup</environment_context>How did <in-app-browser-context source=\"fixture\">private-page ## My request: private-heading</in-app-browser-context>this<command-name>private-command</command-name><command-message>private-message</command-message><command-args>private-args</command-args><local-command-stdout>private-stdout</local-command-stdout><local-command-stderr>private-stderr</local-command-stderr> work?"}}
{"type":"assistant","sessionId":"fixture","message":{"content":[{"type":"text","text":"It worked"},{"type":"tool_use","name":"private-tool-record"}]}}
{"type":"assistant","sessionId":"fixture","message":{"channel":"analysis","content":"private-analysis"}}
`, Object{"source": "claude"})
		memory = put(q, project, owner, "memory", "Memory fixture", "content.md", "Sensitive memory", nil)
	})

	ref := func(r Object) string {
		return "?" + (url.Values{"projectId": {text(r["projectId"])}, "resourceId": {text(r["resourceId"])}}).Encode()
	}
	downloadRef := func(r Object) string {
		return artifactDownloadPath + ref(r) + fmt.Sprintf("&revision=%d", number(r["revision"]))
	}
	link := func(t *testing.T, status int, actor, action string, r Object, bridge bool, version any) Object {
		t.Helper()
		return request(t, status, actor, artifactLinksPath, bridge, Object{
			"action": action, "projectId": r["projectId"], "resourceId": r["resourceId"], "revision": r["revision"], "linkVersion": version,
		})
	}
	public := func(t *testing.T, status int, response Object) Object {
		t.Helper()
		token, ok := strings.CutPrefix(text(response["url"]), dashboard+"/share/")
		if !ok || !validDigest(token) {
			t.Fatal("missing or malformed public artifact URL")
		}
		return request(t, status, "", artifactPublicPath+"?token="+token, true, nil)
	}
	t.Run("catalog spans projects, filters repositories and never exposes hidden rows", func(t *testing.T) {
		capabilities := request(t, 200, "", "/v2/instance", false, nil)
		if number(capabilities["artifactLibrary"]) != 1 || number(capabilities["artifactDownloads"]) != 1 {
			t.Fatal("missing managed capability")
		}
		first := request(t, 200, member, artifactsPath+"?kind=skill", true, nil)
		items := array(first["items"])
		cursor := text(first["nextCursor"])
		if len(items) != 50 || cursor == "" {
			t.Fatalf("first page contains %d items or has no cursor", len(items))
		}
		parsed, err := parseArtifactCursor(cursor)
		if err != nil || parsed.Title != "early 049" {
			t.Fatalf("cursor did not anchor to a visible row: %v %v", parsed, err)
		}
		second := request(t, 200, member, artifactsPath+"?kind=skill&cursor="+cursor, true, nil)
		items = array(second["items"])
		if len(items) != 2 || field(items[0], "id") != skill["resourceId"] ||
			field(items[1], "id") != otherSkill["resourceId"] || second["nextCursor"] != nil {
			t.Fatalf("unexpected second page: %v", second)
		}
		filter := request(t, 200, member, artifactsPath+"?kind=skill&sort=repository&sourceId="+source+"&query=WORKSPACE", true, nil)
		items = array(filter["items"])
		if len(items) != 1 || field(items[0], "repository") != "team/repo" || field(items[0], "projectName") != "Workspace One" ||
			field(items[0], "sharedBy") != "Skill Author" {
			t.Fatalf("unexpected repository filter result: %v", filter)
		}
		request(t, 400, member, artifactsPath+"?kind=memory", true, nil)
		request(t, 400, member, artifactsPath+"?kind=skill&cursor=bad", true, nil)
		request(t, 404, member, artifactDetailPath+ref(hidden), true, nil)
		request(t, 404, outsider, artifactDetailPath+ref(skill), true, nil)
		request(t, 404, owner, artifactDetailPath+ref(memory), true, nil)
	})

	t.Run("downloads the authorized published revision", func(t *testing.T) {
		api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
		defer func() { api.analytics = nil }()
		read := func(r Object, contentType, filename string) []byte {
			t.Helper()
			w := serve(t, http.StatusOK, member, downloadRef(r), true, nil)
			disposition, parts, err := mime.ParseMediaType(w.Header().Get("Content-Disposition"))
			if err != nil || disposition != "attachment" || parts["filename"] != filename ||
				w.Header().Get("Content-Type") != contentType || w.Header().Get("Content-Length") != fmt.Sprint(w.Body.Len()) ||
				w.Header().Get("X-Content-Type-Options") != "nosniff" {
				t.Fatalf("unexpected attachment headers: %v", w.Header())
			}
			return w.Body.Bytes()
		}
		body := read(skill, "application/zip", "workspace-deploy.zip")
		archive, err := zip.NewReader(bytes.NewReader(body), int64(len(body)))
		if err != nil || len(archive.File) != 3 {
			t.Fatalf("invalid skill archive: %v", err)
		}
		for _, f := range archive.File {
			reader, err := f.Open()
			if err != nil {
				t.Fatal(err)
			}
			got, err := io.ReadAll(reader)
			closeErr := reader.Close()
			if err != nil || closeErr != nil {
				t.Fatalf("reading entry %q: %v %v", f.Name, err, closeErr)
			}
			expected := map[string]string{
				"SKILL.md": "# Deploy\nSteps", "scripts/run.sh": "#!/bin/sh\nprintf 'ready\\n'\n", "assets/re\u0301sume\u0301.bin": string([]byte{0, 255, 42}),
			}
			if string(got) != expected[f.Name] || !f.Mode().IsRegular() || (f.Mode().Perm()&0o111 != 0) != (f.Name == "scripts/run.sh") {
				t.Fatalf("unexpected skill entry %q, %s: %q", f.Name, f.Mode(), got)
			}
		}
		if got := string(read(plan, "text/markdown; charset=utf-8", "plan-fixture.md")); got != "# Plan\nWork" {
			t.Fatalf("unexpected plan text: %q", got)
		}
		if got := string(read(session, "text/markdown; charset=utf-8", "session-fixture.md")); got != "# Session fixture\n\n## User\n\n> How did this work?\n\n## Assistant\n\n> It worked\n" {
			t.Fatalf("unexpected session text: %q", got)
		}
		wrongProject := merge(skill, Object{"projectId": other})
		for _, resource := range []Object{hidden, memory, deletedSkill, wrongProject} {
			request(t, 404, member, downloadRef(resource), true, nil)
		}
		request(t, 404, outsider, downloadRef(skill), true, nil)
		request(t, 400, member, artifactDownloadPath+ref(skill), true, nil)
		request(t, 400, member, artifactDownloadPath+ref(skill)+"&revision=9007199254740992", true, nil)
		request(t, 409, member, downloadRef(merge(skill, Object{"revision": number(skill["revision"]) + 1})), true, nil)
		interrupted := httptest.NewRequest(http.MethodGet, dashboardBridgePrefix+downloadRef(skill), nil)
		interrupted.Header.Set("X-Orka-Dashboard-Key", "trusted")
		interrupted.Header.Set("Authorization", "Bearer "+member)
		api.ServeHTTP(interruptedArtifactResponse{httptest.NewRecorder()}, interrupted)
		checkUsage(t,
			expectedUsage{artifactDownloaded, member, sourceDashboard},
			expectedUsage{artifactDownloaded, member, sourceDashboard},
			expectedUsage{artifactDownloaded, member, sourceDashboard},
		)
	})

	t.Run("unsafe skill packages return errors without partial attachments", func(t *testing.T) {
		for index, unsafePath := range []string{"../escape", "C:/escape", "scripts/.. /escape", "script:stream", "scripts/COM1.txt", "skill.md", "SKILL.md/subpath", ".env.local"} {
			var unsafe Object
			run(func(q *Queries) {
				data := []byte("fixture")
				hash := store.putBlob(q, project, data)
				unsafe = put(q, project, owner, "skill", "Unsafe skill", "", "", Object{
					"logicalPath": fmt.Sprintf("unsafe-skill-%d", index), "files": []Object{
						{"path": "SKILL.md", "hash": hash, "size": len(data)},
						{"path": unsafePath, "hash": hash, "size": len(data)},
					},
				})
			})
			w := serve(t, 422, owner, downloadRef(unsafe), true, nil)
			if w.Header().Get("Content-Disposition") != "" || w.Header().Get("Content-Type") != "application/json" {
				t.Fatalf("unsafe path %q returned attachment headers: %v", unsafePath, w.Header())
			}
		}
	})

	t.Run("owners and eligible authors create or revoke a single public revision", func(t *testing.T) {
		api.analytics = newProductAnalytics(analyticsConfig{token: "phc_fixture", idSecret: []byte("fixture")})
		defer func() { api.analytics = nil }()
		info := request(t, 200, member, artifactDetailPath+ref(skill), true, nil)
		if info["text"] != "# Deploy\nSteps" || info["canManageLink"] != true || info["linkActive"] != false || info["linkVersion"] != nil {
			t.Fatalf("unexpected private reader result: %v", info)
		}
		link(t, 403, member, "create", plan, false, nil)
		link(t, 404, outsider, "create", skill, false, nil)
		link(t, 404, owner, "create", memory, false, nil)
		created := link(t, 200, member, "create", skill, false, nil)
		request(t, 400, member, artifactLinksPath, false, Object{
			"action": "revoke", "projectId": project, "resourceId": skill["resourceId"], "revision": skill["revision"],
		})
		doc := public(t, 200, created)
		if len(doc) != 3 || doc["kind"] != "skill" || doc["title"] != skill["title"] || doc["text"] != info["text"] {
			t.Fatalf("public response should contain only the readable document: %v", doc)
		}
		state := request(t, 200, owner, artifactLinksPath+ref(skill)+fmt.Sprintf("&revision=%d", skill["revision"]), false, nil)
		if state["active"] != true || !validUUID(text(state["linkVersion"])) || state["linkVersion"] != created["linkVersion"] {
			t.Fatal("owner could not see the member's active public link version")
		}
		link(t, 409, owner, "create", skill, true, nil)
		replacement := link(t, 200, owner, "create", skill, true, created["linkVersion"])
		public(t, 404, created)
		if replacement["linkVersion"] == created["linkVersion"] {
			t.Fatal("replacement did not rotate its public link version")
		}
		link(t, 409, owner, "revoke", skill, true, created["linkVersion"])
		link(t, 409, owner, "create", skill, true, created["linkVersion"])
		public(t, 200, replacement)
		revoked := link(t, 200, owner, "revoke", skill, true, replacement["linkVersion"])
		if revoked["active"] != false || revoked["linkVersion"] != nil {
			t.Fatal("revocation still reports an active link")
		}
		public(t, 404, replacement)
		link(t, 200, owner, "revoke", skill, true, nil)
		publishedPlan := link(t, 200, owner, "create", plan, true, nil)
		if doc := public(t, 200, publishedPlan); doc["text"] != "# Plan\nWork" {
			t.Fatalf("plan text differs: %v", doc)
		}
		publishedSession := link(t, 200, owner, "create", session, true, nil)
		if got := string(jsonBytes(public(t, 200, publishedSession))); got != `{"kind":"session","messages":[{"role":"user","text":"How did this work?"},{"role":"assistant","text":"It worked"}],"title":"Session fixture"}` {
			t.Fatalf("unexpected public session projection: %s", got)
		}
		token := strings.TrimPrefix(text(publishedSession["url"]), dashboard+"/share/")
		request(t, 401, "", downloadRef(session)+"&token="+token, true, nil)
		checkUsage(t,
			expectedUsage{publicLinkCreated, member, sourceAPI},
			expectedUsage{"public_link_replaced", owner, sourceDashboard},
			expectedUsage{publicLinkRevoked, owner, sourceDashboard},
			expectedUsage{publicLinkCreated, owner, sourceDashboard},
			expectedUsage{publicLinkCreated, owner, sourceDashboard},
		)
	})

	t.Run("permission restoration cannot revive an old link", func(t *testing.T) {
		created := link(t, 200, member, "create", skill, false, nil)
		// The plan link stays active because only the member's skill permission changes.
		planStatus := request(t, 200, owner, artifactLinksPath+ref(plan), false, nil)
		if planStatus["active"] != true {
			t.Fatal("missing project owner's link")
		}
		for i, mode := range []string{"read", "write"} {
			policies := defaultRolePolicies()
			object(policies["member"])["skill"] = mode
			request(t, 200, owner, "/v2/governance/action", false, Object{
				"action": "save-role-policy",
				"input":  Object{"projectId": project, "operationId": newID(), "expectedPolicyRevision": i + 1, "policies": policies},
			})
		}
		public(t, 404, created)
		if state := request(t, 200, owner, artifactLinksPath+ref(plan), false, nil); state["linkVersion"] != planStatus["linkVersion"] {
			t.Fatal("unrelated permission change revoked the owner's link")
		}
	})

	t.Run("stale, deleted, or archived revisions cannot be read publicly", func(t *testing.T) {
		created := link(t, 200, member, "create", skill, false, nil)
		run(func(q *Queries) {
			q.Exec(`update orka.resources set revision=revision+1,payload=jsonb_set(payload,'{revision}',to_jsonb(revision+1))
				where project_id=$1 and id=$2`, project, skill["resourceId"])
		})
		public(t, 404, created)
		link(t, 409, member, "create", skill, false, nil)
		request(t, 409, member, artifactLinksPath+ref(skill)+fmt.Sprintf("&revision=%d", skill["revision"]), false, nil)
		skill["revision"] = number(skill["revision"]) + 1
		created = link(t, 200, member, "create", skill, false, nil)
		run(func(q *Queries) {
			q.Exec("delete from orka.members where project_id=$1 and user_id=$2", project, member)
			q.Exec("insert into orka.members values($1,$2,'member')", project, member)
		})
		public(t, 404, created)
		created = link(t, 200, owner, "create", skill, false, nil)
		run(func(q *Queries) {
			q.Exec("update orka.resources set payload=jsonb_set(payload,'{deleted}','true') where project_id=$1 and id=$2", project, skill["resourceId"])
		})
		public(t, 404, created)
		created = link(t, 200, owner, "create", otherSkill, false, nil)
		for i, action := range []string{"archive", "restore"} {
			run(func(q *Queries) {
				store.mutateProject(q, owner, Object{
					"projectId": other, "action": action, "requestId": newID(), "expectedRevision": i,
				})
			})
			public(t, 404, created)
			if action == "archive" {
				request(t, 404, owner, downloadRef(otherSkill), true, nil)
			}
		}
	})

	t.Run("merged repository filters retain each artifact's original access", func(t *testing.T) {
		original, target := newID(), newID()
		var visiblePlan, restrictedPlan, targetPlan Object
		run(func(q *Queries) {
			q.Exec("insert into orka.project_sources(project_id,id,name,remote_key) values($1,$2,'Original',$3),($1,$4,'Current',null)",
				project, original, githubCloneRemoteKey("https://github.com/team/current.git"), target)
			q.Exec("insert into orka.source_repositories(project_id,source_id,repository) values($1,$2,$3)", project, target,
				Object{"id": "4242", "fullName": "team/current", "cloneUrl": "https://github.com/team/current.git"})
			visiblePlan = put(q, project, owner, "plan", "A visible plan", "content.md", "Visible", Object{"sourceId": original})
			restrictedPlan = put(q, project, owner, "plan", "Restricted plan", "content.md", "Restricted", Object{"sourceId": original})
			targetPlan = put(q, project, owner, "plan", "Current plan", "content.md", "Current", Object{"sourceId": target})
			q.Exec("insert into orka.resource_access values($1,$2,$3,$4)", project, restrictedPlan["resourceId"], member, Object{"mode": "hidden"})
		})
		request(t, 200, owner, "/v2/projects/sources/merge", false, Object{
			"projectId": project, "sourceId": original, "targetSourceId": target,
		})
		read := func(user, sourceID string) []any {
			return array(request(t, 200, user, artifactsPath+"?kind=plan&sourceId="+sourceID, true, nil)["items"])
		}
		rows := read(member, target)
		if len(rows) != 2 || field(rows[0], "id") != visiblePlan["resourceId"] ||
			field(rows[0], "sourceId") != original || field(rows[0], "repository") != "team/current" ||
			field(rows[1], "id") != targetPlan["resourceId"] {
			t.Fatalf("merged filter should group the visible history with the target: %v", rows)
		}
		if rows := read(owner, target); len(rows) != 3 || field(rows[2], "id") != restrictedPlan["resourceId"] {
			t.Fatalf("owner should still see the restricted artifact: %v", rows)
		}
		if rows := read(member, original); len(rows) != 1 || field(rows[0], "id") != visiblePlan["resourceId"] {
			t.Fatalf("original filter should continue to match original artifacts: %v", rows)
		}
		detail := request(t, 200, member, artifactDetailPath+ref(visiblePlan), true, nil)
		if detail["sourceId"] != original || detail["repository"] != "team/current" {
			t.Fatalf("unexpected merged artifact detail: %v", detail)
		}
		request(t, 404, member, artifactDetailPath+ref(restrictedPlan), true, nil)
	})
}
