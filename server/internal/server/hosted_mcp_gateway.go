package server

import (
	"bytes"
	"context"
	"crypto/subtle"
	"errors"
	"fmt"
	"io"
	"net"
	"net/http"
	"net/http/httputil"
	"net/url"
	"regexp"
	"strconv"
	"strings"
	"time"
)

const (
	hostedMCPStandalonePath     = "/mcp"
	hostedMCPStandaloneMetadata = "/.well-known/oauth-protected-resource" + hostedMCPStandalonePath
	hostedMCPInternalPath       = "/_internal/hosted-mcp"
	hostedMCPInternalHealth     = hostedMCPInternalPath + "/health"
	hostedMCPGatewayHeader      = "X-Orka-Hosted-Mcp-Key"
	hostedMCPMaxRequestBytes    = handoffBodyLimit + 4_096 // Space for the JSON-RPC envelope.
	hostedMCPGatewayConcurrency = 16
)

var hostedMCPGatewayKeyPattern = regexp.MustCompile(`^[0-9a-f]{64}$`)

func hostedMCPStandaloneURL(raw, apiOrigin string) (*url.URL, error) {
	parsed, err := parseHTTPURL(raw)
	if err != nil || parsed.Scheme() != "https" || parsed.Port() != "" ||
		raw != "https://"+parsed.Host()+hostedMCPStandalonePath || "https://"+parsed.Host() == apiOrigin {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_PUBLIC_URL must be a separate canonical HTTPS origin with path /mcp")
	}
	return url.Parse(raw)
}

func configureHostedMCPGateway(settings *AuthSettings, env map[string]string) error {
	raw, key := env["ORKA_HOSTED_MCP_PUBLIC_URL"], env["ORKA_HOSTED_MCP_GATEWAY_KEY"]
	prefer := env["ORKA_HOSTED_MCP_PREFER_STANDALONE"]
	if prefer != "" && prefer != "true" && prefer != "false" {
		return fmt.Errorf("ORKA_HOSTED_MCP_PREFER_STANDALONE must be true or false")
	}
	if raw == "" && key == "" && prefer != "true" {
		return nil
	}
	if settings.hostedMCP == nil {
		return fmt.Errorf("standalone Hosted MCP requires Hosted MCP to be enabled")
	}
	apiOrigin, err := canonicalOrigin(settings.PublicURL)
	if err != nil {
		return err
	}
	public, err := hostedMCPStandaloneURL(raw, apiOrigin)
	if err != nil {
		return err
	}
	if !hostedMCPGatewayKeyPattern.MatchString(key) {
		return fmt.Errorf("ORKA_HOSTED_MCP_GATEWAY_KEY must be 32 lowercase hex-encoded bytes")
	}
	settings.hostedMCP.standaloneURL = public.String()
	settings.hostedMCP.gatewayKey = key
	settings.hostedMCP.preferStandalone = prefer == "true"
	return nil
}

func hostedMCPResourceDocument(resource, issuer string) Object {
	return Object{
		"resource": resource, "authorization_servers": []string{issuer}, "scopes_supported": []string{hostedMCPScope, hostedMCPWriteScope},
		"bearer_methods_supported": []string{"header"}, "resource_name": "Orka",
	}
}

func (a *API) hostedMCPInternal(w http.ResponseWriter, r *http.Request) (any, bool, error) {
	config := a.Settings.hostedMCP
	keys := r.Header.Values(hostedMCPGatewayHeader)
	if config == nil || config.standaloneURL == "" || len(keys) != 1 ||
		subtle.ConstantTimeCompare([]byte(keys[0]), []byte(config.gatewayKey)) != 1 {
		return nil, false, &HTTPError{Status: 404, Message: "Not found"}
	}
	if r.URL.Path == hostedMCPInternalHealth {
		if r.Method != http.MethodGet {
			return nil, false, &HTTPError{Status: 405, Message: "Method not allowed"}
		}
		if err := a.Store.Pool.Ping(r.Context()); err != nil {
			return nil, false, &HTTPError{Status: 503, Message: "Hosted MCP unavailable"}
		}
		return Object{"ok": true}, false, nil
	}
	apiOrigin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, false, err
	}
	resourceOrigin := strings.TrimSuffix(config.standaloneURL, hostedMCPStandalonePath)
	return a.serveHostedMCPResource(w, r, apiOrigin, resourceOrigin, hostedMCPStandalonePath)
}

func hostedMCPGateway(env map[string]string) (http.Handler, error) {
	apiOrigin, err := canonicalOrigin(env["ORKA_HOSTED_MCP_API_ORIGIN"])
	if err != nil || apiOrigin != env["ORKA_HOSTED_MCP_API_ORIGIN"] || !strings.HasPrefix(apiOrigin, "https://") {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_API_ORIGIN must be a canonical HTTPS origin")
	}
	public, err := hostedMCPStandaloneURL(env["ORKA_HOSTED_MCP_PUBLIC_URL"], apiOrigin)
	if err != nil {
		return nil, err
	}
	key := env["ORKA_HOSTED_MCP_GATEWAY_KEY"]
	if !hostedMCPGatewayKeyPattern.MatchString(key) {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_GATEWAY_KEY must be 32 lowercase hex-encoded bytes")
	}
	upstream, err := url.Parse(env["ORKA_HOSTED_MCP_UPSTREAM_URL"])
	if err != nil || upstream.Scheme != "http" || upstream.Hostname() == "" || upstream.User != nil ||
		upstream.EscapedPath() != hostedMCPInternalPath || upstream.RawQuery != "" || upstream.ForceQuery || upstream.Fragment != "" {
		return nil, fmt.Errorf("ORKA_HOSTED_MCP_UPSTREAM_URL must be a private HTTP URL with path %s", hostedMCPInternalPath)
	}
	transport := &http.Transport{
		DialContext:           (&net.Dialer{Timeout: 2 * time.Second, KeepAlive: 30 * time.Second}).DialContext,
		MaxIdleConns:          hostedMCPGatewayConcurrency,
		MaxIdleConnsPerHost:   hostedMCPGatewayConcurrency,
		IdleConnTimeout:       60 * time.Second,
		ResponseHeaderTimeout: 30 * time.Second,
	}
	jsonHeaders := func(w http.ResponseWriter) {
		w.Header().Set("Cache-Control", "no-store")
		w.Header().Set("Content-Type", "application/json")
		w.Header().Set("X-Content-Type-Options", "nosniff")
	}
	proxy := &httputil.ReverseProxy{
		Rewrite: func(proxyReq *httputil.ProxyRequest) {
			out := proxyReq.Out
			*out.URL = *upstream
			out.Host = public.Host
			out.Header = make(http.Header)
			// Revision 2026-07-28 says an intermediary must forward Mcp-Param-*
			// headers too. A client sends one only for a tool parameter whose
			// schema sets x-mcp-header, and no Orka tool sets it, so none are
			// forwarded. Add them here if a tool ever does.
			for _, name := range []string{"Accept", "Authorization", "Content-Type", "MCP-Protocol-Version", "Mcp-Method", "Mcp-Name", "Origin"} {
				if values := proxyReq.In.Header.Values(name); len(values) > 0 {
					out.Header[http.CanonicalHeaderKey(name)] = values
				}
			}
			out.Header.Set(hostedMCPGatewayHeader, key)
		},
		Transport: transport,
		ErrorHandler: func(w http.ResponseWriter, _ *http.Request, _ error) {
			jsonHeaders(w)
			writeError(w, &HTTPError{Status: 502, Message: "Hosted MCP upstream unavailable"})
		},
	}

	health := &http.Client{
		Transport: transport, Timeout: 3 * time.Second,
		CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
	}
	healthURL := *upstream
	healthURL.Path = hostedMCPInternalHealth
	origin := public.Scheme + "://" + public.Host
	slots := make(chan struct{}, hostedMCPGatewayConcurrency)
	return http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		jsonHeaders(w)
		if r.URL.EscapedPath() == "/health" && r.Method == http.MethodGet {
			req, err := http.NewRequestWithContext(r.Context(), http.MethodGet, healthURL.String(), nil)
			if err == nil {
				req.Host = public.Host
				req.Header.Set(hostedMCPGatewayHeader, key)
				var resp *http.Response
				resp, err = health.Do(req)
				if err == nil {
					resp.Body.Close()
					if resp.StatusCode == http.StatusOK {
						_, _ = w.Write(jsonBytes(Object{"ok": true}))
						return
					}
				}
			}
			writeError(w, &HTTPError{Status: 503, Message: "Hosted MCP upstream unavailable"})
			return
		}
		if !strings.EqualFold(public.Host, r.Host) || r.Header.Get("Origin") != "" && r.Header.Get("Origin") != origin {
			writeError(w, &HTTPError{Status: 403, Message: "Invalid hosted MCP origin"})
			return
		}
		switch r.URL.EscapedPath() {
		case hostedMCPStandaloneMetadata:
			if r.Method != http.MethodGet {
				w.Header().Set("Allow", "GET")
				writeError(w, &HTTPError{Status: 405, Message: "Method not allowed"})
				return
			}
			_, _ = w.Write(jsonBytes(hostedMCPResourceDocument(public.String(), apiOrigin+hostedMCPIssuerPath)))
		case hostedMCPStandalonePath:
			select {
			case slots <- struct{}{}:
				defer func() { <-slots }()
			default:
				w.Header().Set("Retry-After", "1")
				writeError(w, &HTTPError{Status: 503, Message: "Hosted MCP is busy"})
				return
			}
			if r.ContentLength > hostedMCPMaxRequestBytes {
				writeError(w, &HTTPError{Status: http.StatusRequestEntityTooLarge, Message: "Request exceeds size limit"})
				return
			}
			if r.Body != nil && r.Body != http.NoBody {
				body, err := readBytes(w, r, hostedMCPMaxRequestBytes)
				if err != nil {
					var tooLarge *HTTPError
					if !errors.As(err, &tooLarge) {
						err = bad("Could not read hosted MCP request")
					}
					writeError(w, err)
					return
				}
				r.Body = io.NopCloser(bytes.NewReader(body))
				r.ContentLength = int64(len(body))
				r.TransferEncoding = nil
			}
			// The reverse proxy appends upstream headers. Let the API own
			// these headers whenever it supplies the response.
			w.Header().Del("Cache-Control")
			w.Header().Del("Content-Type")
			w.Header().Del("X-Content-Type-Options")
			proxy.ServeHTTP(w, r)
		default:
			writeError(w, &HTTPError{Status: 404, Message: "Not found"})
		}
	}), nil
}

func runHostedMCPGateway(ctx context.Context, env map[string]string) error {
	ctx, cancel := context.WithCancel(ctx)
	defer cancel()
	handler, err := hostedMCPGateway(env)
	if err != nil {
		return err
	}
	port, err := apiPort(env)
	if err != nil {
		return err
	}
	listener, err := net.Listen("tcp", net.JoinHostPort("", strconv.Itoa(port)))
	if err != nil {
		return err
	}
	server := &http.Server{
		Handler: handler, ReadHeaderTimeout: 5 * time.Second, ReadTimeout: 15 * time.Second,
		WriteTimeout: 45 * time.Second, IdleTimeout: 60 * time.Second, MaxHeaderBytes: 32 << 10,
	}
	stopped := make(chan struct{})
	go func() {
		defer close(stopped)
		<-ctx.Done()
		shutdown, cancel := context.WithTimeout(context.Background(), 35*time.Second)
		defer cancel()
		_ = server.Shutdown(shutdown)
	}()
	err = server.Serve(listener)
	if errors.Is(err, http.ErrServerClosed) {
		<-stopped
		return nil
	}
	return err
}
