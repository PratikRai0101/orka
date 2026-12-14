package server

import "testing"

func TestConnectorToolInventory(t *testing.T) {
	want := map[string]struct {
		title       string
		readOnly    bool
		destructive bool
	}{
		"get_profile":            {"Get profile", true, false},
		"list_projects":          {"List projects", true, false},
		"get_project_context":    {"Get project context", true, false},
		"list_team_members":      {"List team members", true, false},
		"list_sessions":          {"List sessions", true, false},
		handoffMCPList:           {"List browser handoffs", true, false},
		handoffMCPCreate:         {"Create browser handoff", false, false},
		"fetch_resource":         {"Fetch resource", true, false},
		"prepare_claude_handoff": {"Prepare Claude handoff", true, false},
		"search_resources":       {"Search resources", true, false},
		"get_resource_history":   {"Get resource history", true, false},
		"compare_revisions":      {"Compare revisions", true, false},
		"list_skills":            {"List shared skills", true, false},
		"get-feedback":           {"Send Orka feedback", false, false},
		"create_memory":          {"Create memory", false, false},
		"update_plan":            {"Update plan", false, true},
		"get_permissions":        {"Get permissions", true, false},
		"update_permissions":     {"Update permissions", false, true},
		"list_requests":          {"List requests", true, false},
		"review_request":         {"Review request", false, true},
		"resolve_conflict":       {"Resolve conflict", false, true},
	}
	if len(connectorTools) != len(want) {
		t.Errorf("got %d connector tools, want %d", len(connectorTools), len(want))
	}

	seen := make(map[string]bool)
	for _, tool := range connectorTools {
		name := text(tool["name"])
		if seen[name] {
			t.Errorf("duplicate connector tool %q", name)
		}
		seen[name] = true
		expected, ok := want[name]
		if !ok {
			t.Errorf("unexpected connector tool %q", name)
			continue
		}
		t.Run(name, func(t *testing.T) {
			if title := text(tool["title"]); title == "" || title != expected.title {
				t.Errorf("title = %q, want %q", title, expected.title)
			}
			annotations := object(tool["annotations"])
			wantAnnotations := Object{
				"title":           expected.title,
				"readOnlyHint":    expected.readOnly,
				"destructiveHint": expected.destructive,
				"idempotentHint":  name != "get-feedback" && name != handoffMCPCreate,
				"openWorldHint":   name == handoffMCPCreate,
			}
			for key, value := range wantAnnotations {
				if got := annotations[key]; got != value {
					t.Errorf("annotations.%s = %v, want %v", key, got, value)
				}
			}
			if annotations["readOnlyHint"] != (tool["scope"] == "orka.read" || tool["scope"] == "orka.handoffs.read") {
				t.Errorf("readOnlyHint = %v does not match scope %q", annotations["readOnlyHint"], tool["scope"])
			}
			if annotations["readOnlyHint"] == true && annotations["destructiveHint"] == true {
				t.Error("tool is both read-only and destructive")
			}
		})
	}
	for name := range want {
		if !seen[name] {
			t.Errorf("missing connector tool %q", name)
		}
	}
}
