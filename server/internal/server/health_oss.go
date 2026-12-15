//go:build !orka_managed

package server

import (
	"context"
	"errors"
	"net/http"
)

func checkHealthConfig(map[string]string) error { return nil }

func runHealthMonitor(context.Context, map[string]string) error {
	return errors.New("unknown command \"health-monitor\"")
}

func startHealthTraffic(_ context.Context, api *API, _ map[string]string) (http.Handler, error) {
	return api, nil
}

func (a *API) healthAdmin(http.ResponseWriter, *http.Request) (any, bool, error) {
	return unavailableHealthRoute()
}
