//go:build !orka_managed

package server

import "net/http"

type metricsCache struct{}

func parseMetricsExcludeDomains(string) []string { return nil }

func (a *API) metricsAvailable() bool { return false }

func (a *API) metricsAdmin(http.ResponseWriter, *http.Request) (any, bool, error) {
	return nil, false, &HTTPError{Status: http.StatusNotFound, Message: "Not found"}
}
