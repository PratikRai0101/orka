package server

import (
	"encoding/base64"
	"fmt"
	"net/http"
	"slices"
	"strings"
	"time"
)

// MCP revision 2026-07-28 drops the initialize handshake. Each request
// carries its protocol version and the client's capabilities in
// params._meta, and on HTTP repeats the version, the method and the tool or
// resource name in headers. While ORKA_HOSTED_MCP_SKILLS_EXTENSION is on,
// Hosted MCP answers those requests beside the initialize-based versions.
const (
	hostedMCPModernVersion    = "2026-07-28"
	hostedMCPMetaVersion      = "io.modelcontextprotocol/protocolVersion"
	hostedMCPMetaCapabilities = "io.modelcontextprotocol/clientCapabilities"
	hostedMCPMetaServerInfo   = "io.modelcontextprotocol/serverInfo"
	// How long, in milliseconds, a client may keep the discovery result or a
	// list.
	hostedMCPListTTL = 300_000
)

// The initialize-based versions stay listed, so a client that can't use
// 2026-07-28 learns that it can still initialize.
var hostedMCPSupportedVersions = append([]string{hostedMCPModernVersion}, hostedMCPVersions...)

func hostedMCPServerInfo() Object { return Object{"name": "orka", "version": "1.0.0"} }

// configureHostedMCPSkillsExtension reads ORKA_HOSTED_MCP_SKILLS_EXTENSION.
// While it is on, Hosted MCP also answers clients that speak MCP revision
// 2026-07-28, which the Skills extension needs.
func configureHostedMCPSkillsExtension(settings *AuthSettings, value string) error {
	switch value {
	case "", "false":
		return nil
	case "true":
		if settings.hostedMCP == nil {
			return fmt.Errorf("ORKA_HOSTED_MCP_SKILLS_EXTENSION requires Hosted MCP to be enabled")
		}
		settings.hostedMCP.skillsExtension = true
		return nil
	}
	return fmt.Errorf("ORKA_HOSTED_MCP_SKILLS_EXTENSION must be true or false")
}

// hostedMCPModernRequest reports whether a request uses revision 2026-07-28
// or later. The revision serves a request that names a version in _meta by
// its own rules, whatever the header says, so its headers are checked against
// _meta. A request with neither that version nor a header naming 2026-07-28
// or later takes the initialize-based path, as before.
//
// initialize keeps the handshake unless its _meta names 2026-07-28 or later
// and declares the client's capabilities, as in the TypeScript SDK. The
// revision has no initialize, so that request gets Method not found.
func hostedMCPModernRequest(header http.Header, method string, params Object) bool {
	meta := object(params["_meta"])
	version, declared := meta[hostedMCPMetaVersion]
	if method == "initialize" {
		named, _ := version.(string)
		_, capable := meta[hostedMCPMetaCapabilities].(map[string]any)
		return capable && hostedMCPModernDate(named)
	}
	return declared || slices.ContainsFunc(header.Values("MCP-Protocol-Version"), hostedMCPModernDate)
}

// hostedMCPModernDate reports whether a version names 2026-07-28 or a later
// date.
func hostedMCPModernDate(version string) bool {
	_, err := time.Parse(time.DateOnly, version)
	return err == nil && version >= hostedMCPModernVersion
}

// hostedMCPModernFailure is a JSON-RPC error with optional data.
type hostedMCPModernFailure struct {
	code    int
	message string
	data    any
}

// hostedMCPModernCheck refuses a request that revision 2026-07-28 calls
// malformed. The version is checked first, so a client of another revision
// learns which versions to retry with before its other fields are judged by
// this revision's rules.
func hostedMCPModernCheck(header http.Header, method string, params Object) *hostedMCPModernFailure {
	meta := object(params["_meta"])
	version, _ := meta[hostedMCPMetaVersion].(string)
	if version == "" {
		return hostedMCPMissingMeta(hostedMCPMetaVersion)
	}
	if !hostedMCPHeaderMatches(header, "MCP-Protocol-Version", version, false) {
		return hostedMCPHeaderMismatch("MCP-Protocol-Version")
	}
	if version != hostedMCPModernVersion {
		return &hostedMCPModernFailure{-32022, "Unsupported protocol version",
			Object{"supported": hostedMCPSupportedVersions, "requested": version}}
	}
	if _, declared := meta[hostedMCPMetaCapabilities].(map[string]any); !declared {
		return hostedMCPMissingMeta(hostedMCPMetaCapabilities)
	}
	if !hostedMCPHeaderMatches(header, "Mcp-Method", method, false) {
		return hostedMCPHeaderMismatch("Mcp-Method")
	}
	source := ""
	switch method {
	case "tools/call", "prompts/get":
		source = "name"
	case "resources/read":
		source = "uri"
	}
	// Without the name there's nothing for Mcp-Name to mirror, and the method
	// refuses the request as invalid params, as the TypeScript SDK does.
	if name, named := params[source].(string); source != "" && named && !hostedMCPHeaderMatches(header, "Mcp-Name", name, true) {
		return hostedMCPHeaderMismatch("Mcp-Name")
	}
	return nil
}

func hostedMCPMissingMeta(key string) *hostedMCPModernFailure {
	return &hostedMCPModernFailure{-32602, "Invalid params: _meta must include " + key, nil}
}

func hostedMCPHeaderMismatch(name string) *hostedMCPModernFailure {
	return &hostedMCPModernFailure{-32020, "Header mismatch: " + name + " is missing, repeated or different from the request body", nil}
}

// hostedMCPHeaderMatches reports whether a request sends the header once,
// with the body's value. Mcp-Name may send its value Base64-encoded as
// =?base64?...?=, which a value outside printable ASCII must use. Only the
// canonical encoding is accepted, so each value has one spelling.
func hostedMCPHeaderMatches(header http.Header, name, want string, encodable bool) bool {
	values := header.Values(name)
	if len(values) != 1 {
		return false
	}
	value := values[0]
	if encoded, ok := strings.CutPrefix(value, "=?base64?"); ok && encodable {
		if encoded, ok = strings.CutSuffix(encoded, "?="); ok {
			decoded, err := base64.StdEncoding.Strict().DecodeString(encoded)
			return err == nil && string(decoded) == want
		}
	}
	for i := range len(value) {
		if value[i] != '\t' && (value[i] < ' ' || value[i] > '~') {
			return false
		}
	}
	return value == want
}

// serveHostedMCPModern answers a request in revision 2026-07-28. The token
// was checked first, so a request without one still gets 401 and the
// sign-in challenge.
func (a *API) serveHostedMCPModern(w http.ResponseWriter, r *http.Request, apiOrigin string, grant hostedMCPGrant, id any, hasID bool, method string, params Object) (any, bool, error) {
	if !hasID {
		// The revision defines no notifications from clients over HTTP, nor
		// headers for them, and Hosted MCP acts on none.
		w.WriteHeader(http.StatusAccepted)
		return nil, true, nil
	}
	if failure := hostedMCPModernCheck(r.Header, method, params); failure != nil {
		return hostedMCPModernError(w, http.StatusBadRequest, id, *failure)
	}
	var result Object
	var failure *hostedMCPModernFailure
	switch method {
	case "server/discover":
		capabilities := Object{"tools": Object{}, "resources": Object{}}
		if grant.allows("skill") {
			capabilities["extensions"] = Object{hostedMCPSkillsExtension: Object{}}
		}
		result = hostedMCPCacheable(Object{"supportedVersions": hostedMCPSupportedVersions,
			"capabilities": capabilities, "instructions": a.hostedMCPInstructions(r.Context(), grant)})
	case "skills/list", "skills/get":
		if !grant.allows("skill") {
			// Only a connection that can read skills has the extension.
			return hostedMCPRPCError(w, http.StatusNotFound, id, -32601, "Method not found")
		}
		if method == "skills/list" {
			result, failure = a.hostedMCPSkillList(r.Context(), apiOrigin, grant, params)
		} else {
			result, failure = a.hostedMCPSkillGet(r.Context(), apiOrigin, grant, params)
		}
	case "tools/list":
		result = hostedMCPCacheable(Object{"tools": hostedMCPToolList(grant)})
	case "tools/call":
		called, refusal := a.hostedMCPToolCall(r, apiOrigin, grant, params)
		if refusal != "" {
			return hostedMCPRPCError(w, http.StatusOK, id, -32602, refusal)
		}
		result = called
	case "resources/list":
		// Hosts read a skill's files by URI from its manifest, and listing
		// every file of every skill would crowd the host's resource picker.
		result = hostedMCPCacheable(Object{"resources": []any{}})
	case "resources/templates/list":
		result = hostedMCPCacheable(Object{"resourceTemplates": []any{}})
	case "resources/read":
		result, failure = a.hostedMCPSkillRead(r.Context(), apiOrigin, grant, params)
	default:
		// This includes ping and logging/setLevel, which the revision removed,
		// and subscriptions/listen: Hosted MCP sends no change notifications.
		return hostedMCPRPCError(w, http.StatusNotFound, id, -32601, "Method not found")
	}
	if failure != nil {
		return hostedMCPModernError(w, http.StatusOK, id, *failure)
	}
	result["resultType"] = "complete"
	result["_meta"] = Object{hostedMCPMetaServerInfo: hostedMCPServerInfo()}
	return Object{"jsonrpc": "2.0", "id": id, "result": result}, false, nil
}

func hostedMCPModernError(w http.ResponseWriter, status int, id any, failure hostedMCPModernFailure) (any, bool, error) {
	w.WriteHeader(status)
	rpcError := Object{"code": failure.code, "message": failure.message}
	if failure.data != nil {
		rpcError["data"] = failure.data
	}
	return Object{"jsonrpc": "2.0", "id": id, "error": rpcError}, false, nil
}

// hostedMCPCacheable lets the client keep a result for five minutes. Every
// answer depends on the connection's grant, so only that connection may
// reuse it.
func hostedMCPCacheable(result Object) Object {
	result["ttlMs"], result["cacheScope"] = hostedMCPListTTL, "private"
	return result
}
