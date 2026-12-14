package server

import (
	"bytes"
	"context"
	"errors"
	"log"
	"net/http"
	"net/http/httptest"
	"os"
	"strings"
	"testing"
)

func TestServeHTTPLogs500ErrorAndPanicDetails(t *testing.T) {
	var buf bytes.Buffer
	log.SetOutput(&buf)
	defer log.SetOutput(os.Stderr)

	api := NewAPI(&Store{}, AuthSettings{}, "")

	// 1. Non-HTTP 500 error should log method, path, and error.
	api.Authenticate = func(context.Context, string) (string, error) {
		return "", errors.New("db connection refused")
	}
	req := httptest.NewRequest(http.MethodGet, "/v2/projects", nil)
	req.Header.Set("Authorization", "Bearer test-token")
	res := httptest.NewRecorder()
	api.ServeHTTP(res, req)
	if res.Code != 500 {
		t.Fatalf("expected 500, got %d", res.Code)
	}
	logged := buf.String()
	if !strings.Contains(logged, "db connection refused") || !strings.Contains(logged, "/v2/projects") {
		t.Fatalf("expected 500 log to include path and error, got %q", logged)
	}

	// 2. Panic should log panic value and stack trace.
	buf.Reset()
	api.Authenticate = func(context.Context, string) (string, error) {
		panic("boom")
	}
	req2 := httptest.NewRequest(http.MethodGet, "/v2/projects", nil)
	req2.Header.Set("Authorization", "Bearer test-token")
	res2 := httptest.NewRecorder()
	api.ServeHTTP(res2, req2)
	if res2.Code != 500 {
		t.Fatalf("expected 500 on panic, got %d", res2.Code)
	}
	panicLog := buf.String()
	if !strings.Contains(panicLog, "boom") || !strings.Contains(panicLog, "/v2/projects") {
		t.Fatalf("expected panic log to include path and panic value, got %q", panicLog)
	}
}
