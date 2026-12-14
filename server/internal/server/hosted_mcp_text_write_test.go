package server

import (
	"crypto/sha256"
	"encoding/base64"
	"net/http"
	"net/url"
	"regexp"
	"strings"
	"testing"
)

func TestSelfHostedMCPPrivateWriteConsent(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	client := text(f.call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", Object{"client_name": "Only me writer", "redirect_uris": []string{f.callback}}, 201)["client_id"])
	verifier := strings.Repeat("v", 43)
	sum := sha256.Sum256([]byte(verifier))
	scope := hostedMCPScopeFor(true)
	query := url.Values{"client_id": {client}, "redirect_uri": {f.callback}, "response_type": {"code"}, "resource": {f.origin + hostedMCPPath},
		"scope": {scope}, "state": {"private-write"}, "code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])}}
	response := f.request(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), nil, "")
	if response.Code != 303 {
		t.Fatalf("authorize failed: %d %s", response.Code, response.Body)
	}
	location, _ := url.Parse(response.Header().Get("Location"))
	tx := location.Query().Get("transaction")
	cookie := f.api.signSelfHostedToken("consent:"+tx, f.alice+"\twriter@example.test")
	headers := map[string]string{"Content-Type": "application/x-www-form-urlencoded", "Origin": f.origin, "Cookie": selfHostedConsentCookie + "=" + cookie}
	consent := f.request(http.MethodGet, hostedMCPConsentPath+"?transaction="+tx, headers, "")
	for _, permission := range []string{hostedMCPWriteType, hostedMCPMemoryUpdatesType, hostedMCPPrivateWritesType} {
		if !strings.Contains(consent.Body.String(), `name="dataType" value="`+permission+`">`) {
			t.Fatalf("consent must offer %s unchecked: %d %s", permission, consent.Code, consent.Body)
		}
	}
	proof := regexp.MustCompile(`name="proof" value="([^"]+)"`).FindStringSubmatch(consent.Body.String())
	if len(proof) != 2 {
		t.Fatal("consent proof unavailable")
	}
	approve := url.Values{"action": {"approve"}, "transaction": {tx}, "proof": {proof[1]}, "projectId": {f.project},
		"dataType": {"context", hostedMCPWriteType, hostedMCPMemoryUpdatesType, hostedMCPPrivateWritesType}}
	refused := f.request(http.MethodPost, hostedMCPConsentPath, headers, approve.Encode())
	if refused.Code != 200 || !strings.Contains(refused.Body.String(), "Choose Only me items to allow Only me saves") {
		t.Fatalf("approval without Only me items was not refused: %d %s", refused.Code, refused.Body)
	}
	approve.Set("personalCloud", "1")
	approved := f.request(http.MethodPost, hostedMCPConsentPath, headers, approve.Encode())
	if approved.Code != 303 {
		t.Fatalf("approval failed: %d %s", approved.Code, approved.Body)
	}
	callback, _ := url.Parse(approved.Header().Get("Location"))
	form := url.Values{"grant_type": {"authorization_code"}, "client_id": {client}, "resource": {f.origin + hostedMCPPath},
		"code": {callback.Query().Get("code")}, "code_verifier": {verifier}, "redirect_uri": {f.callback}, "scope": {scope}}
	token := f.request(http.MethodPost, hostedMCPOAuthPrefix+"token", map[string]string{"Content-Type": "application/x-www-form-urlencoded"}, form.Encode())
	if token.Code != 200 {
		t.Fatalf("token exchange failed: %s", token.Body)
	}
	decoded, _ := decode(token.Body.Bytes())
	access := text(field(decoded, "access_token"))
	id := newID()
	result, message, failed := f.tool(access, "create_memory", Object{"projectId": f.project, "requestId": id, "audience": audiencePersonal, "title": "Only me", "text": "A private note"})
	if failed || result["audience"] != audiencePersonal {
		t.Fatalf("approved Only me write failed: %v %s", result, message)
	}
	result, message, failed = f.tool(access, "update_memory", Object{"projectId": f.project, "requestId": newID(), "resourceId": id,
		"audience": audiencePersonal, "expectedRevision": 1, "text": "A revised note"})
	if failed || number(field(result["item"], "revision")) != 2 {
		t.Fatalf("approved Only me update failed: %v %s", result, message)
	}

	// A fresh Team-only proposal consent grants neither edit nor personal scope.
	response = f.request(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), nil, "")
	if response.Code != 303 {
		t.Fatalf("Team-only authorize failed: %d %s", response.Code, response.Body)
	}
	location, _ = url.Parse(response.Header().Get("Location"))
	tx = location.Query().Get("transaction")
	headers["Cookie"] = selfHostedConsentCookie + "=" + f.api.signSelfHostedToken("consent:"+tx, f.alice+"\twriter@example.test")
	approve.Set("transaction", tx)
	approve.Set("proof", f.api.signSelfHostedToken("approve:"+tx, f.alice))
	approve.Del("personalCloud")
	approve["dataType"] = []string{"context", hostedMCPWriteType}
	approved = f.request(http.MethodPost, hostedMCPConsentPath, headers, approve.Encode())
	if approved.Code != 303 {
		t.Fatalf("Team-only approval failed: %d %s", approved.Code, approved.Body)
	}
	callback, _ = url.Parse(approved.Header().Get("Location"))
	form.Set("code", callback.Query().Get("code"))
	token = f.request(http.MethodPost, hostedMCPOAuthPrefix+"token", map[string]string{"Content-Type": "application/x-www-form-urlencoded"}, form.Encode())
	if token.Code != 200 {
		t.Fatalf("Team-only token exchange failed: %s", token.Body)
	}
	decoded, _ = decode(token.Body.Bytes())
	access = text(field(decoded, "access_token"))
	if names := f.toolNames(access); !includes(names, "create_memory") || includes(names, "update_memory") {
		t.Fatalf("wrong Team-only text tools: %v", names)
	}
	team := Object{"projectId": f.project, "requestId": newID(), "title": "Team release note", "text": "Check the approved docs."}
	result, message, failed = f.tool(access, "create_memory", team)
	if failed || result["status"] != "published" {
		t.Fatalf("fresh Team-only grant could not create a memory: %v %s", result, message)
	}
	if _, message, failed = f.tool(access, "create_memory", merge(team, Object{"requestId": newID(), "audience": audiencePersonal})); !failed || !strings.Contains(message, "Only me items are unavailable") {
		t.Fatalf("Team-only grant could write personally: %s", message)
	}
}

func TestHostedMCPPrivateWriteConsent(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	path := dashboardBridgePrefix + hostedMCPAuthorizationPath
	client := text(f.call(http.MethodPost, hostedMCPOAuthPrefix+"register", "", Object{"client_name": "Only me writer", "redirect_uris": []string{f.callback}, "token_endpoint_auth_method": "none"}, 201)["client_id"])
	verifier := strings.Repeat("v", 43)
	sum := sha256.Sum256([]byte(verifier))
	start := func(scope string) (string, Object) {
		t.Helper()
		query := url.Values{"client_id": {client}, "redirect_uri": {f.callback}, "response_type": {"code"}, "resource": {f.origin + hostedMCPPath},
			"scope": {scope}, "state": {"private-write"}, "code_challenge_method": {"S256"}, "code_challenge": {base64.RawURLEncoding.EncodeToString(sum[:])}}
		response := f.request(http.MethodGet, hostedMCPOAuthPrefix+"authorize?"+query.Encode(), nil, "")
		if response.Code != 303 {
			t.Fatalf("authorize failed: %d %s", response.Code, response.Body)
		}
		location, _ := url.Parse(response.Header().Get("Location"))
		transaction := location.Query().Get("transaction")
		return transaction, f.call(http.MethodGet, path+"?transaction="+transaction, f.alice, nil, 200)
	}
	types := []string{"context", hostedMCPWriteType, hostedMCPPrivateWritesType}
	for _, scope := range []string{hostedMCPScope, hostedMCPScopeFor(true)} {
		tx, preview := start(scope)
		writable := scope != hostedMCPScope
		if includes(stringsOf(preview["dataTypes"]), hostedMCPPrivateWritesType) != writable {
			t.Fatalf("unexpected preview for %s: %v", scope, preview)
		}
		approve := Object{"transaction": tx, "decision": "approve", "projectIds": []string{f.project}, "personalCloud": true, "dataTypes": types}
		if !writable {
			f.call(http.MethodPost, path, f.alice, approve, 400)
			continue
		}
		for _, invalid := range []Object{
			{"personalCloud": false},
			{"projectIds": []string{}},
			{"dataTypes": []string{"context", hostedMCPPrivateWritesType}},
		} {
			f.call(http.MethodPost, path, f.alice, merge(approve, invalid), 400)
		}
		approved := f.call(http.MethodPost, path, f.alice, approve, 200)
		redirect, _ := url.Parse(text(approved["redirectUrl"]))
		form := url.Values{"grant_type": {"authorization_code"}, "client_id": {client}, "resource": {f.origin + hostedMCPPath},
			"code": {redirect.Query().Get("code")}, "code_verifier": {verifier}, "redirect_uri": {f.callback}, "scope": {scope}}
		token := f.request(http.MethodPost, hostedMCPOAuthPrefix+"token", map[string]string{"Content-Type": "application/x-www-form-urlencoded"}, form.Encode())
		if token.Code != 200 {
			t.Fatalf("token exchange failed: %s", token.Body)
		}
		decoded, _ := decode(token.Body.Bytes())
		result, message, failed := f.tool(text(field(decoded, "access_token")), "create_memory", Object{"projectId": f.project, "requestId": newID(), "audience": audiencePersonal, "title": "Only me", "text": "A private note"})
		if failed || result["audience"] != audiencePersonal {
			t.Fatalf("new approved permission was not usable: %v %s", result, message)
		}
	}
	f.call(http.MethodPost, privateCloudSettingsPath, f.alice, Object{"allowMcpRead": false}, 200)
	if _, preview := start(hostedMCPScopeFor(true)); includes(stringsOf(preview["dataTypes"]), hostedMCPPrivateWritesType) {
		t.Fatalf("paused Only me access offered its write permission: %v", preview)
	}
}

func TestHostedMCPPersonalTextWrites(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	base := []string{"context", hostedMCPWriteType, hostedMCPPrivateWritesType}
	withUpdates := []string{"context", hostedMCPWriteType, hostedMCPPrivateWritesType, hostedMCPMemoryUpdatesType}
	writer, connection := f.connect(f.alice, withUpdates, []string{f.project, f.otherProject}, true, true)
	team, _ := f.connect(f.alice, withUpdates, []string{f.project}, false, true)
	basic, _ := f.connect(f.alice, base, []string{f.project}, true, true)
	readOnly, _ := f.connect(f.alice, withUpdates, []string{f.project}, true, false)
	legacy, _ := f.connect(f.alice, []string{"context", hostedMCPWriteType, hostedMCPMemoryUpdatesType}, []string{f.project}, true, true)
	other, _ := f.connect(f.bob, withUpdates, []string{f.otherProject}, true, true)

	assertAudience := func(token, name string, advertised bool) {
		t.Helper()
		response := f.call(http.MethodPost, hostedMCPPath, token, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/list"}, 200)
		for _, tool := range array(field(response["result"], "tools")) {
			if field(tool, "name") == name {
				audience := field(field(field(tool, "inputSchema"), "properties"), "audience")
				if (audience != nil) != advertised {
					t.Fatalf("%s advertises unexpected audience %v", name, audience)
				}
				return
			}
		}
		t.Fatalf("missing tool %s", name)
	}
	refused := func(token, name string, args Object, expected string) {
		t.Helper()
		response := f.call(http.MethodPost, hostedMCPPath, token, Object{"jsonrpc": "2.0", "id": 1, "method": "tools/call",
			"params": Object{"name": name, "arguments": args}}, 200)
		if rpc := object(response["error"]); number(rpc["code"]) == -32602 && strings.Contains(text(rpc["message"]), expected) {
			return
		}
		result := object(response["result"])
		if content := array(result["content"]); flag(result["isError"]) && len(content) == 1 && strings.Contains(text(field(content[0], "text")), expected) {
			return
		}
		t.Fatalf("%s should refuse %q: %v", name, expected, response)
	}
	save := func(token, name string, args Object, revision int64) Object {
		t.Helper()
		result, message, failed := f.tool(token, name, args)
		if failed || result["status"] != "saved" || result["audience"] != audiencePersonal || number(field(result["item"], "revision")) != revision {
			t.Fatalf("%s should save an Only me item at revision %d: %v %q", name, revision, result, message)
		}
		return result
	}
	for _, name := range []string{"create_memory", "update_plan", "update_memory"} {
		assertAudience(writer, name, true)
		assertAudience(team, name, false)
		assertAudience(legacy, name, false)
	}
	memory := newID()
	create := Object{"projectId": f.project, "requestId": memory, "audience": audiencePersonal, "title": "Personal checklist", "text": "Original text"}
	refused(team, "create_memory", create, "Only me items are unavailable")
	refused(legacy, "create_memory", create, "Only me items are unavailable")
	refused(readOnly, "create_memory", create, "Tool unavailable")
	refused(writer, "create_memory", merge(create, Object{"audience": "all"}), "Invalid tool arguments")
	refused(writer, "create_memory", merge(create, Object{"sourceId": newID()}), "Team memory metadata")
	result := save(writer, "create_memory", create, 1)
	if field(result["item"], "id") != memory || field(result["item"], "projectId") != f.project {
		t.Fatalf("wrong stored metadata: %v", result["item"])
	}
	if retry := save(writer, "create_memory", create, 1); Canonical(retry) != Canonical(result) {
		t.Fatalf("create retry changed the reply: %v", retry)
	}
	refused(writer, "create_memory", merge(create, Object{"audience": audienceTeam}), "Retry ID reused")
	if f.count("select count(*) from orka.resources where project_id=$1 and id=$2", f.project, memory) != 0 ||
		f.count("select count(*) from orka.intake where author=$1 and request_id=$2 and audience='personal' and via_kind='mcp' and via_id=$3", f.alice, memory, connection) != 1 {
		t.Fatal("Only me write did not stay private with one attributed receipt")
	}
	update := Object{"projectId": f.project, "requestId": newID(), "resourceId": memory, "expectedRevision": 1, "audience": audiencePersonal, "text": "Second version"}
	refused(basic, "update_memory", update, "Tool unavailable")
	refused(writer, "update_memory", merge(update, Object{"projectId": f.otherProject}), "Only me item unavailable")
	otherMemory := newID()
	save(writer, "create_memory", merge(create, Object{"requestId": otherMemory, "projectId": f.otherProject}), 1)
	refused(other, "update_memory", merge(update, Object{"resourceId": otherMemory, "projectId": f.otherProject}), "Only me item unavailable")
	result = save(writer, "update_memory", update, 2)
	if retry := save(writer, "update_memory", update, 2); Canonical(retry) != Canonical(result) {
		t.Fatalf("update retry changed the reply: %v", retry)
	}
	refused(writer, "update_memory", merge(update, Object{"requestId": newID()}), "Only me item changed")
	refused(writer, "update_memory", merge(update, Object{"text": "Different retry"}), "Retry ID reused")
	updated := f.call(http.MethodGet, privateCloudItemsPath+"/"+memory, f.alice, nil, 200)
	if field(updated["content"], "text") != "Second version" || updated["title"] != "Personal checklist" {
		t.Fatalf("saved content or omitted title changed: %v", updated)
	}
	plan := newID()
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": plan, "projectId": f.project, "kind": "plan", "title": "Private plan", "content": Object{"text": "First"}}, 200)
	planUpdate := merge(update, Object{"requestId": newID(), "resourceId": plan, "text": "Second"})
	save(basic, "update_plan", planUpdate, 2)
	refused(writer, "update_memory", merge(planUpdate, Object{"requestId": newID(), "expectedRevision": 2}), "Only me item unavailable")
	refused(writer, "update_memory", merge(update, Object{"requestId": newID(), "expectedRevision": 2, "text": "ghp_" + strings.Repeat("s", 35)}), "GitHub token")

	f.call(http.MethodPost, privateCloudSettingsPath, f.alice, Object{"allowMcpRead": false}, 200)
	refused(writer, "create_memory", merge(create, Object{"requestId": newID()}), "Only me items are unavailable")
	f.call(http.MethodPost, privateCloudSettingsPath, f.alice, Object{"allowMcpRead": true}, 200)
	f.exec("update orka.projects set private_saving=false where id=$1", f.project)
	refused(writer, "create_memory", merge(create, Object{"requestId": newID()}), "turned off Only me saving")
	f.exec("update orka.projects set private_saving=true where id=$1", f.project)
	f.exec("update orka.hosted_mcp_project_access set enabled=false where project_id=$1", f.project)
	refused(writer, "create_memory", merge(create, Object{"requestId": newID()}), "Project unavailable")
}

func TestHostedMCPExplicitTeamSharesTheDefaultRetry(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	writer, _ := f.connect(f.alice, []string{"context", hostedMCPWriteType}, []string{f.project}, true, true)
	args := Object{"projectId": f.project, "requestId": newID(), "title": "Team guide", "text": "Check the build."}
	prior, message, failed := f.tool(writer, "create_memory", args)
	if failed || prior["status"] != "published" {
		t.Fatalf("default Team write failed: %v %q", prior, message)
	}
	result, message, failed := f.tool(writer, "create_memory", merge(args, Object{"audience": audienceTeam}))
	if failed || Canonical(result) != Canonical(prior) {
		t.Fatalf("explicit Team did not replay the same operation: %v %q", result, message)
	}
}
