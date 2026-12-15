//go:build orka_managed

package server

import (
	"bytes"
	"context"
	"encoding/json"
	"errors"
	"io"
	"log"
	"net"
	"net/http"
	"os/signal"
	"syscall"
	"time"

	"github.com/whysosaket/orka-api/internal/health"
)

func checkHealthConfig(env map[string]string) error {
	return health.ValidateSlackWebhooks(env)
}

func runHealthMonitor(parent context.Context, env map[string]string) error {
	ctx, cancel := signal.NotifyContext(parent, syscall.SIGTERM, syscall.SIGINT)
	defer cancel()
	return health.Run(ctx, env)
}

func startHealthTraffic(ctx context.Context, api *API, env map[string]string) (http.Handler, error) {
	if Edition != "managed" || env["ORKA_HEALTH_ENABLED"] != "true" || api.Settings.Mode != "cloud" {
		return api, nil
	}
	key := health.Key(api.Settings.dashboardKey)
	if key == "" {
		return api, nil
	}
	listener, err := net.Listen("tcp", ":8082")
	if err != nil {
		return nil, err
	}
	api.healthKey = key
	stats := health.NewTraffic(time.Now())
	server := &http.Server{
		Handler: stats.Handler(key), ReadHeaderTimeout: 3 * time.Second, WriteTimeout: 5 * time.Second,
		IdleTimeout: 20 * time.Second, MaxHeaderBytes: 8192,
	}
	go func() {
		if err := server.Serve(listener); err != nil && !errors.Is(err, http.ErrServerClosed) {
			log.Print("health_traffic_listener_failed")
		}
	}()
	go func() {
		<-ctx.Done()
		_ = server.Close()
	}()
	return stats.Wrap(api), nil
}

var healthClient = &http.Client{
	Timeout:       7 * time.Second,
	CheckRedirect: func(*http.Request, []*http.Request) error { return http.ErrUseLastResponse },
}

func (a *API) healthAdmin(w http.ResponseWriter, r *http.Request) (any, bool, error) {
	if a.healthKey == "" || !fromDashboard(r) || !includes([]string{http.MethodGet, http.MethodPost}, r.Method) {
		return unavailableHealthRoute()
	}
	_, email, err := a.verifiedAccount(r)
	if err != nil {
		return nil, false, err
	}
	permissions, err := a.readDashboardPermissions(r.Context(), email)
	if err != nil {
		return nil, false, err
	}
	if !permissions.Health.allows(dashboardView) {
		return nil, false, &HTTPError{Status: http.StatusForbidden, Message: "Managed health administration is restricted."}
	}
	if r.Method == http.MethodGet && r.URL.RawQuery == "access=1" {
		w.WriteHeader(http.StatusNoContent)
		return nil, true, nil
	}
	if r.URL.RawQuery != "" {
		return nil, false, bad("Invalid health query")
	}
	if r.Method == http.MethodGet {
		result, err := a.healthSnapshot(r, nil, permissions.Health.allows(dashboardManage))
		return result, false, err
	}
	if !permissions.Health.allows(dashboardManage) {
		return nil, false, &HTTPError{Status: http.StatusForbidden, Message: "Health manage access is required to change alert settings."}
	}
	raw, err := readBytes(w, r, health.PolicyBodyLimit)
	if err != nil {
		return nil, false, err
	}
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		lockDashboardAccessForRead(q)
		if !q.Require(dashboardPermissionsForEmail(q, email).Health.allows(dashboardManage), http.StatusForbidden, "Health manage access is required to change alert settings.") {
			return nil
		}
		snapshot, err := a.healthSnapshot(r, raw, true)
		q.Check(err)
		return snapshot
	})
	return result, false, err
}

func (a *API) healthSnapshot(r *http.Request, raw []byte, canManage bool) (any, error) {
	request, err := http.NewRequestWithContext(r.Context(), r.Method, health.MonitorURL+"/snapshot", bytes.NewReader(raw))
	if err != nil {
		return nil, err
	}
	request.Header.Set("Authorization", "Bearer "+a.healthKey)
	response, err := healthClient.Do(request)
	if err == nil {
		defer response.Body.Close()
		switch response.StatusCode {
		case http.StatusOK:
			payload, err := io.ReadAll(io.LimitReader(response.Body, 1<<20))
			var snapshot map[string]json.RawMessage
			if err == nil && json.Unmarshal(payload, &snapshot) == nil && snapshot != nil {
				snapshot["canManage"] = jsonBytes(canManage)
				return snapshot, nil
			}
		case http.StatusBadRequest:
			return nil, bad("Check your alert settings and try again.")
		case http.StatusConflict:
			return nil, &HTTPError{Status: http.StatusConflict, Code: "health_policy_conflict", Message: "Alert settings changed. Reload the page before saving."}
		}
	}
	return nil, &HTTPError{Status: http.StatusServiceUnavailable, Message: "The health monitor is unavailable."}
}
