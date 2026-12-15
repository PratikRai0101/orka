package server

import (
	"bytes"
	"context"
	"encoding/base64"
	"net/http"
	"net/http/httptest"
	"regexp"
	"slices"
	"strings"
	"testing"
)

func TestHostedMCPSkillsExtensionSetting(t *testing.T) {
	env := func(values ...string) map[string]string {
		result := map[string]string{"PUBLIC_URL": "https://sync.example.test", "ORKA_HOSTED_MCP_ENABLED": "true",
			"ORKA_HOSTED_MCP_REDIRECT_URIS": "https://agent.example.test/callback"}
		for i := 0; i < len(values); i += 2 {
			result[values[i]] = values[i+1]
		}
		return result
	}
	for value, want := range map[string]bool{"": false, "false": false, "true": true} {
		settings, err := SettingsFromEnv(env("ORKA_HOSTED_MCP_SKILLS_EXTENSION", value), false)
		if err != nil || settings.hostedMCP.skillsExtension != want {
			t.Fatalf("ORKA_HOSTED_MCP_SKILLS_EXTENSION=%q: %v %v", value, settings.hostedMCP, err)
		}
	}
	for _, invalid := range []map[string]string{
		env("ORKA_HOSTED_MCP_SKILLS_EXTENSION", "yes"), env("ORKA_HOSTED_MCP_SKILLS_EXTENSION", "TRUE"),
		env("ORKA_HOSTED_MCP_SKILLS_EXTENSION", " true"),
		env("ORKA_HOSTED_MCP_ENABLED", "false", "ORKA_HOSTED_MCP_SKILLS_EXTENSION", "true"),
	} {
		if _, err := SettingsFromEnv(invalid, false); err == nil {
			t.Fatalf("accepted an invalid Skills extension setting: %v", invalid)
		}
	}
	if settings, err := SettingsFromEnv(map[string]string{"ORKA_HOSTED_MCP_SKILLS_EXTENSION": "false"}, false); err != nil || settings.hostedMCP != nil {
		t.Fatalf("turning the Skills extension off without Hosted MCP failed: %v", err)
	}
}

// hostedMCPModernMeta is the _meta a 2026-07-28 client sends with every request.
func hostedMCPModernMeta() Object {
	return Object{hostedMCPMetaVersion: hostedMCPModernVersion, hostedMCPMetaCapabilities: Object{},
		"io.modelcontextprotocol/clientInfo": Object{"name": "Era fixture", "version": "1.0.0"}}
}

func TestHostedMCPModernRequestClassification(t *testing.T) {
	declared := Object{"_meta": hostedMCPModernMeta()}
	for _, sample := range []struct {
		method, header string
		params         Object
		modern         bool
	}{
		// Requests without a version in _meta, or a header naming 2026-07-28
		// or later, keep today's handling.
		{"tools/list", "", nil, false},
		{"tools/list", "", Object{"_meta": Object{"progressToken": 1}}, false},
		{"tools/list", "2025-06-18", nil, false},
		{"tools/list", "2024-11-05", nil, false},
		{"tools/list", "latest", nil, false},
		// initialize keeps the handshake unless its _meta is a whole envelope
		// naming 2026-07-28 or later, as in the TypeScript SDK.
		{"initialize", hostedMCPModernVersion, declared, true},
		{"initialize", "", declared, true},
		{"initialize", "", Object{"_meta": Object{hostedMCPMetaVersion: "2099-01-01", hostedMCPMetaCapabilities: Object{}}}, true},
		{"initialize", hostedMCPModernVersion, nil, false},
		{"initialize", hostedMCPModernVersion, Object{"_meta": Object{hostedMCPMetaVersion: hostedMCPModernVersion}}, false},
		{"initialize", "", Object{"_meta": Object{hostedMCPMetaVersion: "2025-11-25", hostedMCPMetaCapabilities: Object{}}}, false},
		{"server/discover", hostedMCPModernVersion, declared, true},
		// A version in _meta makes it a 2026-07-28 request, whatever the header
		// says, so the header is checked against it.
		{"tools/list", "2025-11-25", declared, true},
		{"tools/list", "", Object{"_meta": Object{hostedMCPMetaVersion: "2025-11-25"}}, true},
		// These are checked as modern requests, and refused.
		{"server/discover", hostedMCPModernVersion, nil, true},
		{"server/discover", "", declared, true},
		{"server/discover", "2099-01-01", nil, true},
	} {
		header := http.Header{}
		if sample.header != "" {
			header.Set("MCP-Protocol-Version", sample.header)
		}
		if got := hostedMCPModernRequest(header, sample.method, sample.params); got != sample.modern {
			t.Errorf("%s with header %q and params %v: modern=%v, want %v", sample.method, sample.header, sample.params, got, sample.modern)
		}
	}
}

func TestHostedMCPModernRequestChecks(t *testing.T) {
	encode := func(value string) string {
		return "=?base64?" + base64.StdEncoding.EncodeToString([]byte(value)) + "?="
	}
	headers := func(pairs ...string) http.Header {
		header := http.Header{}
		for i := 0; i < len(pairs); i += 2 {
			header.Add(pairs[i], pairs[i+1])
		}
		return header
	}
	modern := func(method string, extra ...string) http.Header {
		return headers(append([]string{"MCP-Protocol-Version", hostedMCPModernVersion, "Mcp-Method", method}, extra...)...)
	}
	meta := func(version string) Object {
		return Object{"_meta": Object{hostedMCPMetaVersion: version, hostedMCPMetaCapabilities: Object{}}}
	}
	call := func(name string) Object { return merge(meta(hostedMCPModernVersion), Object{"name": name}) }
	read := func(uri string) Object { return merge(meta(hostedMCPModernVersion), Object{"uri": uri}) }
	const ok, invalidParams, mismatch, unsupported = 0, -32602, -32020, -32022
	for _, sample := range []struct {
		about  string
		header http.Header
		method string
		params Object
		code   int
	}{
		{"discovery", modern("server/discover"), "server/discover", meta(hostedMCPModernVersion), ok},
		{"a tool name", modern("tools/call", "Mcp-Name", "list_projects"), "tools/call", call("list_projects"), ok},
		{"an encoded tool name", modern("tools/call", "Mcp-Name", encode("liste_des_données")), "tools/call", call("liste_des_données"), ok},
		{"a resource URI", modern("resources/read", "Mcp-Name", "skill://p/r/n/SKILL.md"), "resources/read", read("skill://p/r/n/SKILL.md"), ok},
		{"a name that looks encoded", modern("tools/call", "Mcp-Name", encode("=?base64?literal?=")), "tools/call", call("=?base64?literal?="), ok},
		{"a name with inner spaces", modern("prompts/get", "Mcp-Name", "two words"), "prompts/get", call("two words"), ok},
		{"no _meta", modern("tools/list"), "tools/list", nil, invalidParams},
		{"no version in _meta", modern("tools/list"), "tools/list", Object{"_meta": Object{hostedMCPMetaCapabilities: Object{}}}, invalidParams},
		{"a version that isn't a string", modern("tools/list"), "tools/list", Object{"_meta": Object{hostedMCPMetaVersion: 20260728, hostedMCPMetaCapabilities: Object{}}}, invalidParams},
		{"no capabilities", modern("tools/list"), "tools/list", Object{"_meta": Object{hostedMCPMetaVersion: hostedMCPModernVersion}}, invalidParams},
		{"null capabilities", modern("tools/list"), "tools/list", Object{"_meta": Object{hostedMCPMetaVersion: hostedMCPModernVersion, hostedMCPMetaCapabilities: nil}}, invalidParams},
		{"no version header", headers("Mcp-Method", "tools/list"), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"a different version header", headers("MCP-Protocol-Version", "2025-11-25", "Mcp-Method", "tools/list"), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"a repeated version header", modern("tools/list", "MCP-Protocol-Version", hostedMCPModernVersion), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"an unsupported version", headers("MCP-Protocol-Version", "2099-01-01", "Mcp-Method", "tools/list"), "tools/list", meta("2099-01-01"), unsupported},
		// Another revision's fields aren't judged by this one's rules.
		{"an unsupported version without capabilities", headers("MCP-Protocol-Version", "2099-01-01"), "tools/list", Object{"_meta": Object{hostedMCPMetaVersion: "2099-01-01"}}, unsupported},
		{"no method header", headers("MCP-Protocol-Version", hostedMCPModernVersion), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"a method header in another case", modern("Tools/List"), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"another method", modern("tools/call", "Mcp-Name", "list_projects"), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"no name header", modern("tools/call"), "tools/call", call("list_projects"), mismatch},
		{"no name header on a read", modern("resources/read"), "resources/read", read("skill://p/r/n/SKILL.md"), mismatch},
		{"no name header on a prompt", modern("prompts/get"), "prompts/get", call("draft"), mismatch},
		{"another name", modern("tools/call", "Mcp-Name", "get_profile"), "tools/call", call("list_projects"), mismatch},
		{"a repeated name", modern("tools/call", "Mcp-Name", "list_projects", "Mcp-Name", "list_projects"), "tools/call", call("list_projects"), mismatch},
		// Without the name the method refuses the request, as invalid params.
		{"a name missing from the body", modern("tools/call", "Mcp-Name", "list_projects"), "tools/call", meta(hostedMCPModernVersion), ok},
		{"no name in the body or the headers", modern("resources/read"), "resources/read", meta(hostedMCPModernVersion), ok},
		{"a name that isn't a string", modern("tools/call", "Mcp-Name", "7"), "tools/call", merge(meta(hostedMCPModernVersion), Object{"name": 7}), ok},
		{"a name outside printable ASCII", modern("tools/call", "Mcp-Name", "liste_des_données"), "tools/call", call("liste_des_données"), mismatch},
		{"a control character", modern("tools/call", "Mcp-Name", "list\x7fprojects"), "tools/call", call("list\x7fprojects"), mismatch},
		{"a name that should have been encoded", modern("tools/call", "Mcp-Name", "=?base64?literal?="), "tools/call", call("=?base64?literal?="), mismatch},
		{"invalid Base64", modern("tools/call", "Mcp-Name", "=?base64?not base64?="), "tools/call", call("not base64"), mismatch},
		// list_projects is bGlzdF9wcm9qZWN0cw== in canonical Base64.
		{"non-canonical Base64", modern("tools/call", "Mcp-Name", "=?base64?bGlzdF9wcm9qZWN0cx==?="), "tools/call", call("list_projects"), mismatch},
		{"unpadded Base64", modern("tools/call", "Mcp-Name", "=?base64?bGlzdF9wcm9qZWN0cw?="), "tools/call", call("list_projects"), mismatch},
		{"uppercase markers", modern("tools/call", "Mcp-Name", "=?BASE64?"+base64.StdEncoding.EncodeToString([]byte("list_projects"))+"?="), "tools/call", call("list_projects"), mismatch},
		{"another encoded name", modern("tools/call", "Mcp-Name", encode("get_profile")), "tools/call", call("list_projects"), mismatch},
		// Only Mcp-Name may be encoded.
		{"an encoded method", headers("MCP-Protocol-Version", hostedMCPModernVersion, "Mcp-Method", encode("tools/list")), "tools/list", meta(hostedMCPModernVersion), mismatch},
		{"an encoded version", headers("MCP-Protocol-Version", encode(hostedMCPModernVersion), "Mcp-Method", "tools/list"), "tools/list", meta(hostedMCPModernVersion), mismatch},
	} {
		failure := hostedMCPModernCheck(sample.header, sample.method, sample.params)
		if sample.code == ok {
			if failure != nil {
				t.Errorf("%s: refused with %+v", sample.about, *failure)
			}
			continue
		}
		if failure == nil || failure.code != sample.code {
			t.Errorf("%s: %+v, want %d", sample.about, failure, sample.code)
			continue
		}
		if data := object(failure.data); sample.code == unsupported &&
			(!slices.Equal(stringsOf(data["supported"]), []string{hostedMCPModernVersion, "2025-11-25", "2025-06-18", "2025-03-26"}) || data["requested"] != "2099-01-01") {
			t.Errorf("%s: data %v", sample.about, failure.data)
		}
	}
}

// mcp posts a JSON-RPC body to Hosted MCP with exactly these headers.
func (f *cliFixture) mcp(headers http.Header, body any) *httptest.ResponseRecorder {
	f.t.Helper()
	req := httptest.NewRequestWithContext(f.t.Context(), http.MethodPost, f.origin+hostedMCPPath, strings.NewReader(string(jsonBytes(body))))
	req.Header = headers.Clone()
	req.Header.Set("Content-Type", "application/json")
	rec := httptest.NewRecorder()
	f.api.ServeHTTP(rec, req)
	return rec
}

// modernHeaders are what a 2026-07-28 client sends with a request.
func modernHeaders(access, method, name string) http.Header {
	headers := http.Header{}
	if access != "" {
		headers.Set("Authorization", "Bearer "+access)
	}
	headers.Set("Accept", "application/json, text/event-stream")
	headers.Set("MCP-Protocol-Version", hostedMCPModernVersion)
	headers.Set("Mcp-Method", method)
	if name != "" {
		headers.Set("Mcp-Name", name)
	}
	return headers
}

func modernBody(method string, params Object) Object {
	return Object{"jsonrpc": "2.0", "id": 1, "method": method, "params": merge(params, Object{"_meta": hostedMCPModernMeta()})}
}

func rpcBody(method string, params Object) Object {
	return Object{"jsonrpc": "2.0", "id": 1, "method": method, "params": params}
}

// modern sends a 2026-07-28 request and returns its status and answer.
func (f *cliFixture) modern(access, method string, params Object) (int, Object) {
	f.t.Helper()
	name := ""
	switch method {
	case "tools/call", "prompts/get":
		name = mcpNameHeader(text(params["name"]))
	case "resources/read":
		name = mcpNameHeader(text(params["uri"]))
	}
	rec := f.mcp(modernHeaders(access, method, name), modernBody(method, params))
	return rec.Code, answerOf(f.t, rec)
}

// mcpNameHeader encodes a name as a 2026-07-28 client does when it can't be
// sent as it is.
func mcpNameHeader(value string) string {
	plain := value == strings.TrimSpace(value) && !(strings.HasPrefix(value, "=?base64?") && strings.HasSuffix(value, "?="))
	for i := range len(value) {
		plain = plain && (value[i] == '\t' || value[i] >= ' ' && value[i] <= '~')
	}
	if plain {
		return value
	}
	return "=?base64?" + base64.StdEncoding.EncodeToString([]byte(value)) + "?="
}

// legacy sends a request as a client that initialized with version, or with
// no version header when version is empty.
func (f *cliFixture) legacy(access, version string, body Object) *httptest.ResponseRecorder {
	f.t.Helper()
	headers := http.Header{}
	headers.Set("Authorization", "Bearer "+access)
	if version != "" {
		headers.Set("MCP-Protocol-Version", version)
	}
	return f.mcp(headers, body)
}

func answerOf(t *testing.T, rec *httptest.ResponseRecorder) Object {
	t.Helper()
	answer, err := decode(rec.Body.Bytes())
	if err != nil {
		t.Fatalf("answered %d with %q", rec.Code, rec.Body)
	}
	return object(answer)
}

// modernResult checks the parts every 2026-07-28 result has, and returns the
// rest.
func modernResult(t *testing.T, answer Object) Object {
	t.Helper()
	result := clone(object(answer["result"]))
	if number(answer["id"]) != 1 || result["resultType"] != "complete" ||
		!bytes.Equal(jsonBytes(field(result["_meta"], hostedMCPMetaServerInfo)), jsonBytes(hostedMCPServerInfo())) {
		t.Fatalf("not a complete 2026-07-28 result: %v", answer)
	}
	delete(result, "resultType")
	delete(result, "_meta")
	return result
}

// With the setting off nothing changes. With it on, a request without
// 2026-07-28 gets the same answer as before.
func TestHostedMCPModernEraLeavesInitializeAlone(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	access, _ := f.connect(f.alice, []string{"context", "skills", "sessions"}, []string{f.project}, false, false)
	notification := rpcBody("notifications/initialized", nil)
	delete(notification, "id")
	requests := []struct {
		version string
		body    Object
	}{
		{"", rpcBody("initialize", Object{"protocolVersion": "2025-11-25", "capabilities": Object{}})},
		{"", rpcBody("initialize", Object{"protocolVersion": "2025-03-26"})},
		// An initialize whose _meta isn't a whole 2026-07-28 envelope keeps the
		// handshake.
		{"", rpcBody("initialize", Object{"protocolVersion": "2025-11-25", "_meta": Object{hostedMCPMetaVersion: hostedMCPModernVersion}})},
		{hostedMCPModernVersion, rpcBody("initialize", Object{"protocolVersion": "2025-11-25",
			"_meta": Object{hostedMCPMetaVersion: "2025-11-25", hostedMCPMetaCapabilities: Object{}}})},
		{"2025-11-25", rpcBody("tools/list", nil)},
		{"2024-11-05", rpcBody("tools/list", nil)},
		{"", rpcBody("tools/call", Object{"name": "list_projects", "arguments": Object{}})},
		{"2025-06-18", rpcBody("tools/call", Object{"name": "create_memory", "arguments": Object{}})},
		{"", rpcBody("ping", nil)},
		{"2025-03-26", rpcBody("resources/list", nil)},
		{"", notification},
	}
	answers := func() []string {
		got := []string{}
		for _, request := range requests {
			rec := f.legacy(access, request.version, request.body)
			got = append(got, http.StatusText(rec.Code)+": "+rec.Body.String())
		}
		return got
	}
	f.api.Settings.hostedMCP.skillsExtension = false
	before := answers()
	// A 2026-07-28 client probing a service with the setting off gets an error
	// that isn't a 2026-07-28 error, so it falls back to initialize.
	probe := f.mcp(modernHeaders(access, "server/discover", ""), modernBody("server/discover", nil))
	if probe.Code != http.StatusBadRequest || probe.Body.String() != `{"error":{"code":-32600,"message":"Unsupported MCP protocol version"},"id":1,"jsonrpc":"2.0"}` {
		t.Fatalf("a modern probe with the setting off: %d %s", probe.Code, probe.Body)
	}
	f.api.Settings.hostedMCP.skillsExtension = true
	if after := answers(); !slices.Equal(before, after) {
		t.Fatalf("turning the setting on changed answers without 2026-07-28:\nbefore %q\nafter  %q", before, after)
	}
	initialized := object(answerOf(t, f.legacy(access, "", requests[0].body))["result"])
	if !bytes.Equal(jsonBytes(initialized["capabilities"]), []byte(`{"tools":{}}`)) || initialized["protocolVersion"] != "2025-11-25" {
		t.Fatalf("initialize changed: %v", initialized)
	}
}

func TestHostedMCPModernEra(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.hostedMCP.skillsExtension = true
	access, _ := f.connect(f.alice, []string{"context", "skills", "sessions"}, []string{f.project}, false, false)

	status, discovered := f.modern(access, "server/discover", nil)
	discovery := modernResult(t, discovered)
	initialized := object(answerOf(t, f.legacy(access, "", rpcBody("initialize", Object{"protocolVersion": "2025-11-25"})))["result"])
	instructions := text(discovery["instructions"])
	if status != http.StatusOK || instructions == "" || instructions != initialized["instructions"] || len(instructions) >= 4096 ||
		!slices.Equal(stringsOf(discovery["supportedVersions"]), []string{hostedMCPModernVersion, "2025-11-25", "2025-06-18", "2025-03-26"}) ||
		!bytes.Equal(jsonBytes(discovery["capabilities"]), []byte(`{"extensions":{"io.modelcontextprotocol/skills":{}},"resources":{},"tools":{}}`)) ||
		number(discovery["ttlMs"]) != 300_000 || discovery["cacheScope"] != "private" {
		t.Fatalf("server/discover: %d %v", status, discovered)
	}

	// The tools are the ones initialize-based clients get, in the same order.
	status, listed := f.modern(access, "tools/list", nil)
	tools := modernResult(t, listed)
	before := answerOf(t, f.legacy(access, "2025-11-25", rpcBody("tools/list", nil)))
	if status != http.StatusOK || !bytes.Equal(jsonBytes(tools["tools"]), jsonBytes(field(before["result"], "tools"))) ||
		number(tools["ttlMs"]) != 300_000 || tools["cacheScope"] != "private" || tools["nextCursor"] != nil {
		t.Fatalf("tools/list: %d %v", status, listed)
	}
	for name, message := range map[string]string{"made_up": "Unknown hosted tool",
		"create_memory": "Tool unavailable for this Orka connection. Check the project's access and the connection's permissions."} {
		status, refused := f.modern(access, "tools/call", Object{"name": name, "arguments": Object{}})
		if failure := object(refused["error"]); status != http.StatusOK || number(failure["code"]) != -32602 || failure["message"] != message || number(refused["id"]) != 1 {
			t.Fatalf("tools/call %s: %d %v", name, status, refused)
		}
	}
	// A call without a tool name, or a read without a URI, is refused as
	// invalid params, whatever Mcp-Name says.
	for method, name := range map[string]string{"tools/call": "list_projects", "resources/read": "skill://p/r/n/SKILL.md"} {
		rec := f.mcp(modernHeaders(access, method, name), modernBody(method, nil))
		if answer := answerOf(t, rec); rec.Code != http.StatusOK || number(field(answer["error"], "code")) != -32602 || number(answer["id"]) != 1 {
			t.Fatalf("%s without its name: %d %s", method, rec.Code, rec.Body)
		}
	}

	// Methods this revision removed, and ones Hosted MCP doesn't serve.
	for _, method := range []string{"initialize", "ping", "subscriptions/listen", "logging/setLevel", "prompts/list", "prompts/get", "completion/complete", "made/up"} {
		status, refused := f.modern(access, method, Object{"name": "draft"})
		if failure := object(refused["error"]); status != http.StatusNotFound || number(failure["code"]) != -32601 || number(refused["id"]) != 1 {
			t.Fatalf("%s: %d %v", method, status, refused)
		}
	}

	// Refusals are 2026-07-28 errors, so the client doesn't fall back.
	unsupported := modernHeaders(access, "tools/list", "")
	unsupported.Set("MCP-Protocol-Version", "2099-01-01")
	// An initialize-based version in the header doesn't excuse a request whose
	// _meta names a version from the header checks.
	older := modernHeaders(access, "tools/list", "list_projects")
	older.Set("MCP-Protocol-Version", "2025-11-25")
	unversioned := modernHeaders(access, "tools/list", "")
	unversioned.Del("MCP-Protocol-Version")
	for _, refusal := range []struct {
		about   string
		headers http.Header
		body    Object
		code    int64
	}{
		{"an unsupported version", unsupported, rpcBody("tools/list", Object{"_meta": merge(hostedMCPModernMeta(), Object{hostedMCPMetaVersion: "2099-01-01"})}), -32022},
		{"an initialize-based version header", older, modernBody("tools/call", Object{"name": "get_profile"}), -32020},
		{"a version in _meta without the header", unversioned, rpcBody("tools/list", Object{"_meta": merge(hostedMCPModernMeta(), Object{hostedMCPMetaVersion: "2025-11-25"})}), -32020},
		{"a method header for another method", modernHeaders(access, "tools/call", "list_projects"), modernBody("tools/list", nil), -32020},
		{"a name header for another tool", modernHeaders(access, "tools/call", "get_profile"), modernBody("tools/call", Object{"name": "list_projects"}), -32020},
		{"no _meta", modernHeaders(access, "tools/list", ""), rpcBody("tools/list", nil), -32602},
	} {
		rec := f.mcp(refusal.headers, refusal.body)
		answer := answerOf(t, rec)
		failure := object(answer["error"])
		if rec.Code != http.StatusBadRequest || number(failure["code"]) != refusal.code || number(answer["id"]) != 1 {
			t.Fatalf("%s: %d %s", refusal.about, rec.Code, rec.Body)
		}
		if refusal.code == -32022 && (!slices.Equal(stringsOf(field(failure["data"], "supported")), stringsOf(discovery["supportedVersions"])) ||
			field(failure["data"], "requested") != "2099-01-01") {
			t.Fatalf("the version error doesn't list the supported versions: %s", rec.Body)
		}
	}

	// A 2026-07-28 request has the same 64 KiB limit as any other, apart from
	// tool calls that carry a handoff or inbox images.
	padded := func(size int) int {
		body := modernBody("tools/list", Object{"padding": ""})
		body = modernBody("tools/list", Object{"padding": strings.Repeat("x", size-len(jsonBytes(body)))})
		return f.mcp(modernHeaders(access, "tools/list", ""), body).Code
	}
	if atLimit, overLimit := padded(65_536), padded(65_537); atLimit != http.StatusOK || overLimit != http.StatusRequestEntityTooLarge {
		t.Fatalf("2026-07-28 requests of 64 KiB and one byte more: %d, %d", atLimit, overLimit)
	}

	// The token is checked first, so a 2026-07-28 client signs in, then asks again.
	unsigned := f.mcp(modernHeaders("", "server/discover", ""), modernBody("server/discover", nil))
	if unsigned.Code != http.StatusUnauthorized ||
		!strings.Contains(unsigned.Header().Get("WWW-Authenticate"), `resource_metadata="`+f.origin+hostedMCPResourceMetadata+`"`) {
		t.Fatalf("a modern request without a token: %d %v", unsigned.Code, unsigned.Header())
	}
	// A notification gets no answer. The revision sets no headers for one.
	notification := modernBody("notifications/cancelled", Object{"requestId": 1})
	delete(notification, "id")
	bare := http.Header{"Authorization": {"Bearer " + access}, "Mcp-Protocol-Version": {hostedMCPModernVersion}}
	for _, headers := range []http.Header{modernHeaders(access, "notifications/cancelled", ""), modernHeaders(access, "notifications/progress", ""), bare} {
		if accepted := f.mcp(headers, notification); accepted.Code != http.StatusAccepted || accepted.Body.Len() != 0 {
			t.Fatalf("a modern notification with %v: %d %s", headers, accepted.Code, accepted.Body)
		}
	}
	// Sessions don't exist: a session ID is ignored, and none is issued.
	sessioned := modernHeaders(access, "tools/list", "")
	sessioned.Set("Mcp-Session-Id", "fixture-session")
	if rec := f.mcp(sessioned, modernBody("tools/list", nil)); rec.Code != http.StatusOK || rec.Header().Get("Mcp-Session-Id") != "" {
		t.Fatalf("a session ID changed the answer: %d %v", rec.Code, rec.Header())
	}
	get := httptest.NewRequestWithContext(t.Context(), http.MethodGet, f.origin+hostedMCPPath, nil)
	get.Header = modernHeaders(access, "server/discover", "")
	rec := httptest.NewRecorder()
	f.api.ServeHTTP(rec, get)
	if rec.Code != http.StatusMethodNotAllowed {
		t.Fatalf("GET: %d", rec.Code)
	}
}

// Skills will be read as skill:// resources. Until then nothing is listed, and
// no read finds anything.
func TestHostedMCPModernResources(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	f.api.Settings.hostedMCP.skillsExtension = true
	access, _ := f.connect(f.alice, []string{"context", "skills", "sessions"}, []string{f.project}, false, false)
	for method, key := range map[string]string{"resources/list": "resources", "resources/templates/list": "resourceTemplates"} {
		status, listed := f.modern(access, method, nil)
		result := modernResult(t, listed)
		if status != http.StatusOK || !bytes.Equal(jsonBytes(result[key]), []byte("[]")) ||
			number(result["ttlMs"]) != 300_000 || result["cacheScope"] != "private" || len(result) != 3 {
			t.Fatalf("%s: %d %v", method, status, listed)
		}
	}
	root := "skill://" + f.project + "/" + newID()
	for _, uri := range []string{root + "/fixture/SKILL.md", root + "/fixture/r%C3%A9f%C3%A9rence.md", root + "/réglages/SKILL.md", "file:///etc/hosts"} {
		status, missing := f.modern(access, "resources/read", Object{"uri": uri})
		failure := object(missing["error"])
		if status != http.StatusOK || number(failure["code"]) != -32602 || failure["message"] != "Resource not found" ||
			field(failure["data"], "uri") != uri || number(missing["id"]) != 1 {
			t.Fatalf("resources/read %s: %d %v", uri, status, missing)
		}
	}
}

// Tools that read the clock, or mint a ticket or link, answer differently each
// time, so those parts are masked before the eras are compared.
var hostedMCPEraVaries = map[string]bool{"prepare_claude_handoff": true, hostedMCPSyncStatusTool: true, hostedMCPCLILoginTool: true, handoffMCPCreate: true}
var hostedMCPEraMasks = []*regexp.Regexp{
	regexp.MustCompile(`\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(\.\d+)?(Z|[+-]\d{2}:\d{2})`),
	regexp.MustCompile(`thencee_ticket_[A-Za-z0-9_-]{43}`),
	regexp.MustCompile(`/handoff/[0-9a-f]{64}`),
	regexp.MustCompile(`\d{2}:\d{2} UTC`),
	regexp.MustCompile(`\d{1,2} [A-Z][a-z]{2} \d{4}`),
}

// hostedMCPEraStep calls one tool. args runs just before the call, so a step
// can read what an earlier one made.
type hostedMCPEraStep struct {
	name string
	args func() Object
}

// eraSteps saves what the contract tools read, and lists a call of every tool.
// compareEras puts each call's structured content in results.
func (f *cliFixture) eraSteps(results map[string]Object) []hostedMCPEraStep {
	f.t.Helper()
	f.api.Settings.hostedMCP.thenceePackage = "thencee@^0.2"
	f.api.Settings.teamCompactSessions = true
	f.t.Cleanup(func() {
		for _, query := range []string{"delete from orka.inbox_messages where author_id=$1", "delete from orka.product_feedback where user_id=$1",
			"delete from orka.handoffs where created_by=$1"} {
			if _, err := f.store.Pool.Exec(context.Background(), query, f.alice); err != nil {
				f.t.Log(err)
			}
		}
	})
	memory, memoryRevision := f.push(f.alice, f.project, "memory", "content.md", "Era parity notes\n")
	plan, planRevision := f.push(f.alice, f.project, "plan", "content.md", "Era plan\n")
	skill, skillRevision := f.push(f.alice, f.project, "skill", "SKILL.md", "# Era skill\n")
	f.shareSession(f.alice, f.project, "Era session", "Finished the era work")
	privateMemory, privateSkill, privateSession, request := newID(), newID(), newID(), newID()
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": privateMemory, "kind": "memory", "title": "Era memory",
		"content": Object{"text": "Only me era notes"}}, 200)
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": privateSkill, "kind": "skill", "title": "Era skill",
		"content": Object{"files": []any{Object{"path": "SKILL.md", "content": "# Only me era skill\n"}}}}, 200)
	f.call(http.MethodPost, privateCloudItemsPath, f.alice, Object{"id": privateSession, "kind": "session", "title": "Era tools", "toolDetailsConsent": "selected",
		"content": Object{"format": cloudTranscriptFormat, "provider": "pi", "includeToolCalls": true, "turns": []Object{
			{"role": "user", "text": "Read the notes"},
			{"role": "assistant", "text": "Read them", "tools": []Object{{"name": "read", "input": "NOTES.md", "output": "era fixture output"}}},
		}}}, 200)
	f.exec("insert into orka.review_requests values($1,$2,$3,$2::uuid::text,$4,'{}')", f.project, request, f.alice, Object{"id": request,
		"projectId": f.project, "author": f.alice, "type": "access", "title": "Memory access", "requestedClass": "memory", "status": "pending",
		"policyRevision": 1, "createdAt": stamp()})

	message := func() string { return text(results[hostedMCPInboxSend]["id"]) }
	return []hostedMCPEraStep{
		// A write with a request ID runs once; the 2026-07-28 call repeats it
		// and gets the stored result.
		{"create_memory", fixed(Object{"projectId": f.project, "requestId": newID(), "title": "Era finding", "text": "Captured in both eras."})},
		{"update_plan", fixed(Object{"projectId": f.project, "resourceId": plan, "requestId": newID(), "expectedRevision": planRevision, "text": "Era plan, revised."})},
		{hostedMCPUpdateMemoryTool, fixed(Object{"projectId": f.project, "resourceId": memory, "requestId": newID(),
			"expectedRevision": memoryRevision, "text": "Era parity notes\nCaptured in both eras.\n"})},
		{hostedMCPInboxSend, fixed(Object{"id": newID(), "audience": "private", "title": "Era handoff", "body": "Check both eras.", "sourceAgent": inboxAgentCodex})},
		{hostedMCPInboxReply, func() Object {
			return Object{"messageId": message(), "id": newID(), "body": "Checked.", "sourceAgent": inboxAgentCodex}
		}},
		// A claim can't repeat, so both eras send a stale revision.
		{hostedMCPInboxUpdate, func() Object { return Object{"id": message(), "action": "claim", "expectedRevision": 9} }},
		{handoffMCPCreate, fixed(handoffTestInput())},
		{feedbackTool, fixed(Object{"category": "bug", "text": "Era parity feedback", "requestId": newID()})},
		{hostedMCPCLILoginTool, fixed(Object{})},
		{hostedMCPSyncTool, fixed(Object{})},
		{hostedMCPSyncStatusTool, fixed(Object{})},
		{"list_projects", fixed(Object{})},
		{"get_profile", fixed(Object{})},
		{"list_team_members", fixed(Object{"projectId": f.project})},
		{"get_project_context", fixed(Object{"projectId": f.project})},
		{"search_resources", fixed(Object{"projectId": f.project, "query": "era"})},
		{"fetch_resource", fixed(Object{"projectId": f.project, "resourceId": memory})},
		{hostedMCPReadProjectResource, fixed(Object{"projectId": f.project, "resourceId": memory})},
		{"get_resource_history", fixed(Object{"projectId": f.project, "resourceId": plan})},
		{"compare_revisions", func() Object {
			current := f.count("select revision from orka.resources where project_id=$1 and id=$2", f.project, plan)
			return Object{"projectId": f.project, "resourceId": plan, "fromRevision": planRevision, "toRevision": current}
		}},
		{"list_sessions", fixed(Object{"projectId": f.project})},
		{"get_session_tools", fixed(Object{"audience": "personal", "resourceId": privateSession, "expectedRevision": 1})},
		{"prepare_claude_handoff", fixed(Object{"projectId": f.project, "goal": "Continue the era work", "resourceIds": []string{memory}})},
		{"list_skills", fixed(Object{"projectId": f.project})},
		{"get_skill_file", fixed(Object{"projectId": f.project, "resourceId": skill, "expectedRevision": skillRevision, "path": "SKILL.md"})},
		{"list_requests", fixed(Object{"projectId": f.project})},
		{hostedMCPInboxList, fixed(Object{})},
		{hostedMCPInboxRead, func() Object { return Object{"id": message()} }},
		{hostedMCPInboxListReplies, func() Object { return Object{"messageId": message()} }},
		{handoffMCPList, fixed(Object{})},
		{"list_private_items", fixed(Object{})},
		{"fetch_private_item", fixed(Object{"id": privateMemory})},
		{"get_private_skill_file", fixed(Object{"id": privateSkill, "expectedRevision": 1, "path": "SKILL.md"})},
	}
}

// compareEras calls every step as an initialize-based client with the setting
// off, then as a 2026-07-28 client, and fails unless both get the same answer,
// refusals included. It returns the initialize-based answers by tool.
func (f *cliFixture) compareEras(access string, steps []hostedMCPEraStep, results map[string]Object) map[string]Object {
	f.t.Helper()
	answers := map[string]Object{}
	for _, step := range steps {
		params := Object{"name": step.name, "arguments": step.args()}
		f.api.Settings.hostedMCP.skillsExtension = false
		before := f.legacy(access, "2025-11-25", rpcBody("tools/call", params))
		legacy := answerOf(f.t, before)
		f.api.Settings.hostedMCP.skillsExtension = true
		status, modern := f.modern(access, "tools/call", params)
		if before.Code != status || !bytes.Equal(eraComparable(f.t, step.name, legacy, false), eraComparable(f.t, step.name, modern, true)) {
			f.t.Fatalf("%s differs between eras:\nlegacy %d %s\nmodern %d %s", step.name, before.Code, before.Body, status, jsonBytes(modern))
		}
		results[step.name] = object(field(legacy["result"], "structuredContent"))
		answers[step.name] = legacy
	}
	return answers
}

// eraComparable is a tool call's answer without what only 2026-07-28 adds to
// a result, and with the parts that vary masked.
func eraComparable(t *testing.T, name string, answer Object, modern bool) []byte {
	t.Helper()
	if modern && answer["error"] == nil {
		answer = Object{"jsonrpc": answer["jsonrpc"], "id": answer["id"], "result": modernResult(t, answer)}
	}
	return eraMasked(name, answer)
}

// Every tool gives a 2026-07-28 client what it gives an initialize-based
// client with the setting off.
func TestHostedMCPToolsMatchAcrossEras(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	results := map[string]Object{}
	steps := f.eraSteps(results)
	access, _ := f.connect(f.alice, hostedMCPDataTypes, []string{f.project}, true, true)
	answers := f.compareEras(access, steps, results)
	called := []string{}
	for _, step := range steps {
		called = append(called, step.name)
		answer := answers[step.name]
		if answer["error"] != nil || flag(field(answer["result"], "isError")) != (step.name == hostedMCPInboxUpdate) {
			t.Fatalf("%s gave a fixture the wrong answer: %v", step.name, answer)
		}
	}
	advertised, _ := hostedMCPContract(t)
	if !slices.Equal(slices.Sorted(slices.Values(called)), slices.Sorted(slices.Values(advertised))) {
		t.Fatalf("the steps call %v, the contract has %v", called, advertised)
	}
	// The connection can call every tool, and both eras list them alike.
	_, listed := f.modern(access, "tools/list", nil)
	names := []string{}
	for _, tool := range array(modernResult(t, listed)["tools"]) {
		names = append(names, text(field(tool, "name")))
	}
	legacyList := answerOf(t, f.legacy(access, "", rpcBody("tools/list", nil)))
	if !slices.Equal(slices.Sorted(slices.Values(names)), slices.Sorted(slices.Values(advertised))) ||
		!bytes.Equal(jsonBytes(field(listed["result"], "tools")), jsonBytes(field(legacyList["result"], "tools"))) {
		t.Fatalf("tools/list differs between eras or from the contract: %v", names)
	}
	// A write that can't repeat runs in 2026-07-28 too.
	message := text(results[hostedMCPInboxSend]["id"])
	status, claimed := f.modern(access, "tools/call", Object{"name": hostedMCPInboxUpdate, "arguments": Object{"id": message, "action": "claim", "expectedRevision": 1}})
	if status != http.StatusOK || field(modernResult(t, claimed)["structuredContent"], "status") != "claimed" {
		t.Fatalf("a 2026-07-28 claim: %d %v", status, claimed)
	}
}

// The eras agree under narrower grants too, refusals included, so the
// 2026-07-28 path can't let a connection call more than its grant allows.
func TestHostedMCPToolsMatchAcrossErasUnderNarrowGrants(t *testing.T) {
	for _, sample := range []struct {
		about, mode     string
		types           []string
		personal, write bool
		// Tools the grant leaves out. A wider grant on either path would
		// change their answer there.
		refused []string
		// The project's Hosted MCP access is turned off once the connection
		// is made, so it has no active project.
		projectOff bool
	}{
		{"read-only team context", "cloud", []string{"context"}, false, false,
			[]string{hostedMCPSyncTool, hostedMCPUpdateMemoryTool, "list_private_items", "list_skills", "list_sessions"}, false},
		// Self-hosted servers have no Dashboard, so they take no writes that
		// need it.
		{"self-hosted", "self-hosted", hostedMCPDataTypes, true, true,
			[]string{"create_memory", "update_plan", hostedMCPUpdateMemoryTool, handoffMCPList, handoffMCPCreate, feedbackTool}, false},
		// Without a project, what a connection can do depends on whether it
		// reads Only me items.
		{"no active project", "cloud", hostedMCPDataTypes, false, true,
			[]string{"list_projects", "get_project_context", hostedMCPUpdateMemoryTool, hostedMCPInboxList, handoffMCPList, "list_private_items"}, true},
	} {
		t.Run(sample.about, func(t *testing.T) {
			f := newCLIFixture(t, sample.mode)
			results := map[string]Object{}
			steps := f.eraSteps(results)
			access, _ := f.connect(f.alice, sample.types, []string{f.project}, sample.personal, sample.write)
			if sample.projectOff {
				f.exec("update orka.hosted_mcp_project_access set enabled=false,changed_at=now() where project_id=$1", f.project)
			}
			answers := f.compareEras(access, steps, results)
			for _, name := range sample.refused {
				if answers[name]["error"] == nil {
					t.Fatalf("%s wasn't refused: %v", name, answers[name])
				}
			}
			// And both list the same tools.
			f.api.Settings.hostedMCP.skillsExtension = false
			legacyList := answerOf(t, f.legacy(access, "2025-11-25", rpcBody("tools/list", nil)))
			f.api.Settings.hostedMCP.skillsExtension = true
			_, listed := f.modern(access, "tools/list", nil)
			if tools := modernResult(t, listed)["tools"]; !bytes.Equal(jsonBytes(tools), jsonBytes(field(legacyList["result"], "tools"))) {
				t.Fatalf("tools/list differs between eras: %v", tools)
			}
		})
	}
}

func fixed(args Object) func() Object { return func() Object { return args } }

func eraMasked(name string, result Object) []byte {
	raw := jsonBytes(result)
	if hostedMCPEraVaries[name] {
		for _, mask := range hostedMCPEraMasks {
			raw = mask.ReplaceAll(raw, []byte("<varies>"))
		}
	}
	return raw
}
