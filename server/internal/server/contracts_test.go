package server

import (
	"os"
	"testing"
)

func TestCanonicalProtocolFixtures(t *testing.T) {
	bytes, err := os.ReadFile("testdata/protocol.json")
	if err != nil {
		t.Fatal(err)
	}
	v, err := decode(bytes)
	if err != nil {
		t.Fatal(err)
	}
	fixture := object(v)
	for _, raw := range array(fixture["origins"]) {
		row := object(raw)
		if origin, err := canonicalOrigin(text(row["input"])); err != nil || origin != text(row["origin"]) {
			t.Errorf("browser origin %q: %q != %q (%v)", row["input"], origin, row["origin"], err)
		}
	}
	for i, raw := range array(fixture["canonicals"]) {
		row := object(raw)
		if got := Canonical(row["value"]); got != text(row["canonical"]) {
			t.Errorf("canonical %d: %q != %q", i, got, row["canonical"])
		}
		if got := Hash(row["value"]); got != text(row["hash"]) {
			t.Errorf("hash %d differs", i)
		}
	}
	for i, raw := range array(fixture["merges"]) {
		row := object(raw)
		base, current, incoming := text(row["base"]), text(row["current"]), text(row["incoming"])
		if got := MergeText(base, current, incoming); got != text(row["merged"]) {
			t.Fatalf("merge %d: %q != %q (base %q, current %q, incoming %q)", i, got, row["merged"], base, current, incoming)
		}
		got, _ := decode(jsonBytes(DiffText(base, incoming)))
		if Canonical(got) != Canonical(row["edits"]) {
			t.Fatalf("edits %d differ: %s != %s", i, Canonical(got), Canonical(row["edits"]))
		}
	}
	for i, raw := range array(fixture["cases"]) {
		row := object(raw)
		_, err := ValidateContract(text(row["name"]), row["value"])
		if (err == nil) != flag(row["valid"]) {
			t.Errorf("validation %d (%s): got %v, want valid=%v", i, row["name"], err, row["valid"])
		}
	}
}

func TestMemoryProviderNamesSupportedAssistants(t *testing.T) {
	const id = "12345678-1234-4123-8123-123456789012"
	for provider, valid := range map[string]bool{
		"codex": true, "claude": true, "pi": true, "opencode": true, "antigravity": true, "manual": true,
		"cursor": false, "OpenCode": false, "shared": false, "": false,
	} {
		metadata := Object{"topic": "Runtime", "scope": "", "provider": provider}
		resource := Object{"resourceId": id, "kind": "memory", "source": "shared", "logicalPath": "knowledge/" + id + ".md", "title": "Runtime", "deleted": false, "memory": metadata,
			"files": []any{Object{"path": "content.md", "hash": Hash("fixture"), "size": 12, "executable": false}}}
		for name, value := range map[string]any{
			"memoryMetadata": metadata,
			"resourceInput":  resource,
			"change":         Object{"version": 2, "id": id, "projectId": id, "deviceId": id, "baseRevision": 0, "resource": resource},
		} {
			if _, err := ValidateContract(name, value); (err == nil) != valid {
				t.Errorf("%s with provider %q: got %v, want valid=%v", name, provider, err, valid)
			}
		}
	}
}
