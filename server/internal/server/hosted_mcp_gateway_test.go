package server

import (
	"bytes"
	"encoding/base64"
	"io"
	"mime"
	"net/http"
	"net/http/httptest"
	"slices"
	"strings"
	"testing"
)

func TestHostedMCPGatewayRoutesOnlyMCP(t *testing.T) {
	const (
		public = "https://mcp.example.test"
		api    = "https://api.example.test"
	)
	key := strings.Repeat("6a", 32)
	imageRequest := jsonBytes(Object{"jsonrpc": "2.0", "id": 42, "method": "tools/call", "params": Object{
		"name": hostedMCPInboxSend, "arguments": Object{
			"id": newID(), "audience": "private", "title": "Fixture", "body": "Synthetic image.",
			"images": []Object{inboxTestImage("fixture.png", inboxTestPNG(t, 160))},
		},
	}})
	expectedChallenge := `Bearer resource_metadata="https://mcp.example.test/.well-known/oauth-protected-resource/mcp", error="invalid_token"`
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.Host != "mcp.example.test" || r.Header.Get(hostedMCPGatewayHeader) != key ||
			r.Header.Get("X-Orka-Dashboard-Key") != "" || r.Header.Get("Cookie") != "" || r.Header.Get("X-Forwarded-For") != "" || r.URL.RawQuery != "" {
			t.Error("gateway sent unexpected host, header, or query to private API")
		}
		switch r.URL.Path {
		case hostedMCPInternalHealth:
			w.WriteHeader(http.StatusOK)
		case hostedMCPInternalPath:
			body, err := io.ReadAll(r.Body)
			if err != nil || string(body) != `{"jsonrpc":"2.0"}` && !bytes.Equal(body, imageRequest) ||
				r.Header.Get("MCP-Protocol-Version") != "2025-11-25" ||
				r.Header.Get("Authorization") != "Bearer fixture-token" {
				t.Error("gateway changed MCP request")
			}
			w.Header().Set("Cache-Control", "no-store")
			w.Header().Set("Content-Type", "application/json")
			w.Header().Set("X-Content-Type-Options", "nosniff")
			if r.Header.Get("Accept") != "application/json" {
				w.Header().Set("WWW-Authenticate", expectedChallenge)
				w.WriteHeader(http.StatusUnauthorized)
			}
			_, _ = io.WriteString(w, `{"jsonrpc":"2.0"}`)
		default:
			t.Errorf("unexpected route sent to API: %s", r.URL.Path)
			w.WriteHeader(http.StatusBadGateway)
		}
	}))
	t.Cleanup(upstream.Close)
	gateway, err := hostedMCPGateway(map[string]string{
		"ORKA_HOSTED_MCP_API_ORIGIN":   api,
		"ORKA_HOSTED_MCP_PUBLIC_URL":   public + "/mcp",
		"ORKA_HOSTED_MCP_GATEWAY_KEY":  key,
		"ORKA_HOSTED_MCP_UPSTREAM_URL": upstream.URL + hostedMCPInternalPath,
	})
	if err != nil {
		t.Fatal(err)
	}
	for _, path := range []string{hostedMCPInternalPath, hostedMCPOAuthPrefix + "token", "/v2/private-data", "/%6Dcp"} {
		rec := httptest.NewRecorder()
		gateway.ServeHTTP(rec, httptest.NewRequest(http.MethodGet, public+path, nil))
		if rec.Code != http.StatusNotFound {
			t.Errorf("unexpected status %d for %s", rec.Code, path)
		}
	}
	health := httptest.NewRecorder()
	gateway.ServeHTTP(health, httptest.NewRequest(http.MethodGet, "http://localhost/health", nil))
	if health.Code != http.StatusOK {
		t.Fatalf("gateway health = %d", health.Code)
	}
	discovery := httptest.NewRecorder()
	gateway.ServeHTTP(discovery, httptest.NewRequest(http.MethodGet, public+hostedMCPStandaloneMetadata, nil))
	value, err := decode(discovery.Body.Bytes())
	if err != nil || field(value, "resource") != public+"/mcp" ||
		!includes(stringsOf(field(value, "authorization_servers")), api+hostedMCPIssuerPath) ||
		!slices.Equal(stringsOf(field(value, "scopes_supported")), []string{"orka.read", "orka.write"}) ||
		discovery.Header().Get("Cache-Control") != "no-store" {
		t.Fatalf("unexpected gateway discovery: %s", discovery.Body)
	}
	rec := httptest.NewRecorder()
	req := httptest.NewRequest(http.MethodPost, public+"/mcp?ignored=1", strings.NewReader(`{"jsonrpc":"2.0"}`))
	req.Header.Set(hostedMCPGatewayHeader, "untrusted")
	req.Header.Set("X-Orka-Dashboard-Key", "untrusted")
	req.Header.Set("Cookie", "secret=fixture")
	req.Header.Set("X-Forwarded-For", "192.0.2.1")
	req.Header.Set("Authorization", "Bearer fixture-token")
	req.Header.Set("MCP-Protocol-Version", "2025-11-25")
	gateway.ServeHTTP(rec, req)
	challenge := rec.Header().Get("WWW-Authenticate")
	if rec.Code != http.StatusUnauthorized || challenge != expectedChallenge {
		t.Fatalf("gateway failed to relay the MCP response: %d %v", rec.Code, rec.Header())
	}
	checkRelayHeaders := func(headers http.Header) {
		t.Helper()
		contentType, _, err := mime.ParseMediaType(strings.Join(headers.Values("Content-Type"), ", "))
		if err != nil || contentType != "application/json" {
			t.Fatalf("invalid proxied Content-Type: %v", headers.Values("Content-Type"))
		}
		for name, expected := range map[string]string{"Cache-Control": "no-store", "X-Content-Type-Options": "nosniff"} {
			if values := headers.Values(name); len(values) != 1 || values[0] != expected {
				t.Fatalf("invalid proxied %s: %v", name, values)
			}
		}
	}
	checkRelayHeaders(rec.Header())
	success := httptest.NewRecorder()
	req = httptest.NewRequest(http.MethodPost, public+"/mcp", strings.NewReader(`{"jsonrpc":"2.0"}`))
	req.Header.Set("Authorization", "Bearer fixture-token")
	req.Header.Set("MCP-Protocol-Version", "2025-11-25")
	req.Header.Set("Accept", "application/json")
	gateway.ServeHTTP(success, req)
	if success.Code != http.StatusOK {
		t.Fatalf("gateway response = %d", success.Code)
	}
	checkRelayHeaders(success.Header())
	imageCall := httptest.NewRecorder()
	req = httptest.NewRequest(http.MethodPost, public+"/mcp", bytes.NewReader(imageRequest))
	req.Header.Set("Authorization", "Bearer fixture-token")
	req.Header.Set("MCP-Protocol-Version", "2025-11-25")
	req.Header.Set("Content-Type", "application/json")
	req.Header.Set("Accept", "application/json")
	gateway.ServeHTTP(imageCall, req)
	if imageCall.Code != http.StatusOK {
		t.Fatalf("gateway rejected the synthetic image request: %d", imageCall.Code)
	}
	foreign := httptest.NewRequest(http.MethodPost, public+"/mcp", nil)
	foreign.Header.Set("Origin", "https://example.invalid")
	denied := httptest.NewRecorder()
	gateway.ServeHTTP(denied, foreign)
	if denied.Code != http.StatusForbidden {
		t.Fatalf("foreign origin = %d", denied.Code)
	}
	oversize := httptest.NewRequest(http.MethodPost, public+"/mcp", strings.NewReader(strings.Repeat("x", hostedMCPMaxRequestBytes+1)))
	oversize.ContentLength = -1
	limited := httptest.NewRecorder()
	gateway.ServeHTTP(limited, oversize)
	if limited.Code != http.StatusRequestEntityTooLarge {
		t.Fatalf("oversize request = %d", limited.Code)
	}
}

// From revision 2026-07-28 a request repeats its method, and the name of the
// tool or resource it uses, in headers that the API compares with the body.
func TestHostedMCPGatewayForwardsRequestMetadata(t *testing.T) {
	forwarded := make(chan http.Header, 1)
	upstream := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		forwarded <- r.Header.Clone()
		_, _ = io.WriteString(w, `{"jsonrpc":"2.0"}`)
	}))
	t.Cleanup(upstream.Close)
	gateway, err := hostedMCPGateway(map[string]string{
		"ORKA_HOSTED_MCP_API_ORIGIN":   "https://api.example.test",
		"ORKA_HOSTED_MCP_PUBLIC_URL":   "https://mcp.example.test/mcp",
		"ORKA_HOSTED_MCP_GATEWAY_KEY":  strings.Repeat("6a", 32),
		"ORKA_HOSTED_MCP_UPSTREAM_URL": upstream.URL + hostedMCPInternalPath,
	})
	if err != nil {
		t.Fatal(err)
	}
	req := httptest.NewRequest(http.MethodPost, "https://mcp.example.test/mcp", strings.NewReader(`{"jsonrpc":"2.0"}`))
	req.Header.Set("MCP-Protocol-Version", "2026-07-28")
	req.Header.Set("Mcp-Method", "resources/read")
	// Duplicates pass through, so the API can refuse them.
	req.Header.Add("Mcp-Name", "=?base64?"+base64.StdEncoding.EncodeToString([]byte("skill://café/SKILL.md"))+"?=")
	req.Header.Add("Mcp-Name", "skill://other/SKILL.md")
	// No Orka tool asks for a parameter header, and the revision has no
	// sessions, so neither reaches the API.
	req.Header.Set("Mcp-Param-Region", "us-west1")
	req.Header.Set("Mcp-Session-Id", "fixture-session")
	gateway.ServeHTTP(httptest.NewRecorder(), req)
	headers := <-forwarded
	for _, name := range []string{"MCP-Protocol-Version", "Mcp-Method", "Mcp-Name"} {
		if got := headers.Values(name); !slices.Equal(got, req.Header.Values(name)) {
			t.Errorf("gateway forwarded %s as %v, want %v", name, got, req.Header.Values(name))
		}
	}
	for _, name := range []string{"Mcp-Param-Region", "Mcp-Session-Id"} {
		if got := headers.Values(name); len(got) != 0 {
			t.Errorf("gateway forwarded %s as %v", name, got)
		}
	}
}
