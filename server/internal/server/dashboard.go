package server

import (
	"context"
	"crypto/subtle"
	"net/http"
)

const dashboardBridgePrefix = "/internal/dashboard"
const healthAdminPath = "/v2/health/admin"
const metricsAdminPath = "/v2/metrics/admin"

func unavailableHealthRoute() (any, bool, error) {
	return nil, false, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
}

type dashboardContextKey struct{}

func fromDashboard(r *http.Request) bool {
	trusted, _ := r.Context().Value(dashboardContextKey{}).(bool)
	return trusted
}

func (s AuthSettings) dashboardBridgeEnabled() bool {
	return s.Mode == "cloud" && s.DashboardURL != "" && s.dashboardKey != ""
}

func (s AuthSettings) dashboardRequest(r *http.Request, path string) *http.Request {
	if !s.dashboardBridgeEnabled() ||
		subtle.ConstantTimeCompare([]byte(r.Header.Get("X-Orka-Dashboard-Key")), []byte(s.dashboardKey)) != 1 {
		return nil
	}

	allowed := false
	switch r.Method {
	case http.MethodGet:
		allowed = includes([]string{"/v2/instance", "/auth/authorize", "/auth/callback", "/auth/verify", "/authorize", dashboardAccessPath, desktopUpdatesAdminPath, healthAdminPath, metricsAdminPath, artifactsPath, artifactDetailPath, artifactPublicPath, artifactDownloadPath, artifactLinksPath, handoffPublicPath, handoffDownloadPath, handoffViewPath, handoffViewDownload, "/v2/hosted-mcp/authorization", "/v2/hosted-mcp/connections", feedbackPath, productFeedbackPath}, path) || invitePath.MatchString(path)
	case http.MethodPost:
		allowed = includes([]string{"/auth/otp", "/auth/token", "/auth/logout", "/mcp/connect", dashboardAccessPath, desktopUpdatesAdminPath, healthAdminPath, artifactLinksPath, dashboardUsagePath, lifecyclePath, productFeedbackPath, "/v2/hosted-mcp/authorization", "/v2/hosted-mcp/connections", connectionRevertPath, "/v2/join"}, path)
	}
	if !allowed && !privateCloudDashboardRoute(r.Method, path) && !inboxDashboardRoute(r.Method, path) {
		return nil
	}

	bridge := r.Clone(context.WithValue(r.Context(), dashboardContextKey{}, true))
	bridge.URL.Path, bridge.URL.RawPath = path, ""
	bridge.RequestURI = bridge.URL.RequestURI()
	bridge.Header.Del("X-Orka-Dashboard-Key")
	return bridge
}
