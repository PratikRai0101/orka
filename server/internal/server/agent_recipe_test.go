package server

import (
	"net/http"
	"net/http/httptest"
	"os"
	"os/exec"
	"path/filepath"
	"strings"
	"sync/atomic"
	"testing"
)

func TestAgentRecipeAgainstHostedMCP(t *testing.T) {
	f := newCLIFixture(t, "self-hosted")
	python, err := exec.LookPath("python3")
	if err != nil {
		t.Skip("python3 is required to exercise the agent recipe")
	}
	var proxyToken atomic.Pointer[string]
	service := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		if token := proxyToken.Load(); token != nil && r.URL.Path == hostedMCPPath && r.Header.Get("Authorization") == "" {
			r.Header.Set("Authorization", "Bearer "+*token)
		}
		f.api.ServeHTTP(w, r)
	}))
	t.Cleanup(service.Close)
	f.origin, f.api.Settings.PublicURL = service.URL, service.URL
	f.enableAgentSeats()

	seat := text(field(f.agentSeatAction(f.alice, "create", Object{
		"name": "Recipe assistant", "knowledgeRole": "contributor", "requestId": newID(),
	}, 200)["seat"], "id"))
	issue := Object{"seatId": seat, "write": true, "requestId": newID()}
	writer := text(f.agentSeatAction(f.alice, "issue-key", issue, 200)["credential"])
	created, message, failed := f.tool(writer, "create_memory", Object{
		"projectId": f.project, "requestId": newID(), "title": "Recipe context",
		"text": "Orka published this context for the recipe.",
	})
	if failed || created["status"] != "published" {
		t.Fatalf("Seed recipe context: %v %s", created, message)
	}
	issued := f.agentSeatAction(f.alice, "issue-key", merge(issue, Object{
		"write": false, "requestId": newID(),
	}), 200)
	key := text(issued["credential"])
	keyPath := filepath.Join(t.TempDir(), "agent-token")
	if err := os.WriteFile(keyPath, []byte(key+"\n"), 0600); err != nil {
		t.Fatal(err)
	}
	state := t.TempDir()
	run := func(args []string, project string, source ...string) (string, error) {
		t.Helper()
		cmd := exec.CommandContext(t.Context(), args[0], args[1:]...)
		cmd.Env = append(os.Environ(),
			"ORKA_AGENT_MCP_URL="+text(field(issued["key"], "resource")),
			"ORKA_AGENT_PROJECT_ID="+project,
			"ORKA_AGENT_SEAT_ID="+seat,
			"ORKA_AGENT_STATE_DIR="+state,
			"ORKA_AGENT_KEY=", "ORKA_AGENT_KEY_FILE=", "ORKA_AGENT_PROXY_AUTH=")
		cmd.Env = append(cmd.Env, source...)
		out, err := cmd.CombinedOutput()
		if strings.Contains(string(out), key) {
			t.Fatal("Recipe exposed its key")
		}
		return string(out), err
	}
	verify := []string{python, "-B", "../../scripts/agent-recipes/read-context.py", "verify"}
	context := []string{python, "-B", "../../scripts/agent-recipes/read-context.py", "context"}
	vm := []string{"sh", "../../scripts/agent-recipes/run-vm.sh"}
	if out, err := run(verify, f.project, "ORKA_AGENT_KEY="+key); err != nil ||
		!strings.Contains(out, seat) || !strings.Contains(out, f.project) {
		t.Fatalf("Recipe verify: %v %s", err, out)
	}
	if out, err := run(context, f.project, "ORKA_AGENT_KEY_FILE="+keyPath); err != nil ||
		!strings.Contains(out, "Orka published this context for the recipe.") {
		t.Fatalf("Recipe read: %v %s", err, out)
	}
	if out, err := run(context, f.otherProject, "ORKA_AGENT_KEY_FILE="+keyPath); err == nil ||
		!strings.Contains(out, "did not grant exactly the expected project") || strings.Contains(out, "Recipe context") {
		t.Fatalf("Recipe project check: %v %s", err, out)
	}
	proxyToken.Store(&key)
	if out, err := run(verify, f.project, "ORKA_AGENT_PROXY_AUTH=1"); err != nil || !strings.Contains(out, seat) {
		t.Fatalf("Recipe verify through simulated header injection: %v %s", err, out)
	}
	proxyToken.Store(nil)

	var redirected atomic.Bool
	target := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		redirected.Store(true)
		w.WriteHeader(http.StatusOK)
	}))
	t.Cleanup(target.Close)
	redirect := httptest.NewServer(http.HandlerFunc(func(w http.ResponseWriter, r *http.Request) {
		http.Redirect(w, r, target.URL+hostedMCPPath, http.StatusFound)
	}))
	t.Cleanup(redirect.Close)
	if out, err := run(verify, f.project, "ORKA_AGENT_KEY="+key, "ORKA_AGENT_MCP_URL="+redirect.URL+hostedMCPPath); err == nil ||
		!strings.Contains(out, "HTTP 302") || redirected.Load() {
		t.Fatalf("Recipe did not block a credential-bearing redirect: %v %s", err, out)
	}

	if out, err := run(vm, f.project, "ORKA_AGENT_KEY_FILE="+keyPath); err != nil || out != "" {
		t.Fatalf("VM launcher: %v %s", err, out)
	}
	resultPath := filepath.Join(state, "context.json")
	result, err := os.ReadFile(resultPath)
	if err != nil || !strings.Contains(string(result), "Orka published this context for the recipe.") {
		t.Fatalf("VM launcher did not save context: %v", err)
	}
	if info, err := os.Stat(resultPath); err != nil || info.Mode().Perm() != 0600 {
		t.Fatal("VM launcher output was not private")
	}

	if err := os.Chmod(keyPath, 0644); err != nil {
		t.Fatal(err)
	}
	if out, err := run(verify, f.project, "ORKA_AGENT_KEY_FILE="+keyPath); err == nil ||
		!strings.Contains(out, "must be a private file") {
		t.Fatalf("Recipe file permission check: %v %s", err, out)
	}
	if err := os.Chmod(keyPath, 0600); err != nil {
		t.Fatal(err)
	}
	f.agentSeatAction(f.alice, "revoke-key", Object{"seatId": seat, "keyId": field(issued["key"], "id")}, http.StatusOK)
	if out, err := run(vm, f.project, "ORKA_AGENT_KEY_FILE="+keyPath); err == nil ||
		!strings.Contains(out, "HTTP 401") {
		t.Fatalf("Recipe revocation: %v %s", err, out)
	}
	if after, err := os.ReadFile(resultPath); err != nil || string(result) != string(after) {
		t.Fatal("A failed run replaced the prior VM result")
	}
}
