package server

import (
	"fmt"
	"net/http"
	"net/http/httptest"
	"strings"
	"sync/atomic"
	"testing"
)

func TestVerifyCandidateChecksLocalAPIWithoutProbingDashboard(t *testing.T) {
	var dashboardChecks atomic.Int32
	dashboard := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if r.URL.Path != "/health" {
			http.NotFound(w, r)
			return
		}
		dashboardChecks.Add(1)
		fmt.Fprint(w, `{"ok":true}`)
	}))
	defer dashboard.Close()

	for _, tt := range []struct {
		name      string
		health    int
		magicLink bool
		origin    string
		want      string
	}{
		{name: "ready", health: 200, magicLink: true, origin: dashboard.URL},
		{name: "database unavailable", health: 503, magicLink: true, origin: dashboard.URL, want: "service health check failed (HTTP 503)"},
		{name: "provider unavailable", health: 200, origin: dashboard.URL, want: "managed auth capabilities check failed"},
		{name: "wrong browser origin", health: 200, magicLink: true, origin: "https://other.example", want: "managed dashboard origin was not advertised"},
	} {
		t.Run(tt.name, func(t *testing.T) {
			api := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
				switch r.URL.Path {
				case "/health":
					w.WriteHeader(tt.health)
					fmt.Fprint(w, `{"ok":true}`)
				case "/v2/instance":
					fmt.Fprintf(w, `{"version":1,"mode":"cloud","auth":{"github":true,"magicLink":%t,"browserOrigin":%q}}`, tt.magicLink, tt.origin)
				default:
					http.NotFound(w, r)
				}
			}))
			defer api.Close()
			env := map[string]string{"PORT": strings.TrimPrefix(api.URL, "http://127.0.0.1:"), "DASHBOARD_URL": dashboard.URL}
			before := dashboardChecks.Load()
			err := verifyCandidate(t.Context(), env)
			if dashboardChecks.Load() != before {
				t.Fatal("candidate made a public Dashboard request")
			}
			if tt.want != "" {
				if err == nil || err.Error() != tt.want {
					t.Fatalf("verifyCandidate error = %v, want %q", err, tt.want)
				}
				return
			}
			if err != nil {
				t.Fatal(err)
			}
			if err := verifyDeployment(t.Context(), api.URL, dashboard.URL, ""); err != nil {
				t.Fatal(err)
			}
			if dashboardChecks.Load() != before+1 {
				t.Fatal("public deployment verification missed the Dashboard health check")
			}
		})
	}
}
