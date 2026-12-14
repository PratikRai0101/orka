package server

import (
	"slices"
	"testing"
)

// The app and the thencee CLI skip the same names: os_metadata_names_match_the_api
// in apps/mac/src-tauri/crates/orka-core/src/paths.rs in quaylabshq/orka pins
// their list to this table. Change both together.
func TestOSMetadataNames(t *testing.T) {
	folders := []string{"__MACOSX", ".Spotlight-V100", ".Trashes", ".fseventsd"}
	files := []string{".DS_Store", "Icon\r", "Thumbs.db", "ehthumbs.db", "desktop.ini", ".directory"}
	if !slices.Equal(osMetadataFolders, folders) || !slices.Equal(osMetadataFiles, files) || osMetadataPrefix != "._" {
		t.Fatalf("metadata folders %q, files %q and prefix %q differ from the app's", osMetadataFolders, osMetadataFiles, osMetadataPrefix)
	}
}

// A file is metadata by its own name or by a folder it is in, in exact case.
func TestOSMetadataPaths(t *testing.T) {
	for path, want := range map[string]bool{
		".DS_Store": true, "references/deep/.DS_Store": true, "scripts/.DS_Store": true, "Icon\r": true, "assets/Icon\r": true,
		"Thumbs.db": true, "assets/ehthumbs.db": true, "desktop.ini": true, ".directory": true,
		"._SKILL.md": true, "scripts/._run.sh": true,
		"__MACOSX/SKILL.md": true, "__MACOSX/._SKILL.md": true, "assets/__MACOSX/logo.png": true,
		".Spotlight-V100/Store-V2/index": true, ".Trashes/501/old.md": true, ".fseventsd/0001": true,
		// Other names, a metadata name in another case, and a folder named
		// like a metadata file, or a file like a metadata folder, aren't.
		"SKILL.md": false, ".ds_store": false, ".DS_STORE": false, "notes.DS_Store": false, ".DS_Store.md": false, "Icon": false,
		"Icon\r.md": false, "thumbs.db": false, "Desktop.ini": false, ".directory.md": false, "_run.sh": false, "a._b": false,
		".DS_Store/notes.md": false, "._assets/logo.png": false, "__MACOSX": false, "__macosx/SKILL.md": false,
		".Trashes": false, "notes/.fseventsd": false,
	} {
		if osMetadata(path) != want {
			t.Errorf("%q is metadata: %t", path, !want)
		}
	}
	manifest := []any{Object{"path": "SKILL.md"}, Object{"path": ".DS_Store"}, Object{"path": "__MACOSX/._SKILL.md"}, Object{"path": "notes.md"}}
	before := Canonical(manifest)
	if kept := withoutOSMetadata(manifest); Canonical(kept) != Canonical([]any{manifest[0], manifest[3]}) || Canonical(manifest) != before {
		t.Fatalf("without metadata: %v, from %v", kept, manifest)
	}
}

// Validation accepts older apps' uploads, which hold whatever metadata was in
// the skill folder. Icon\r was never accepted, since no path takes a control
// character.
func TestValidationAcceptsOSMetadata(t *testing.T) {
	files := []any{Object{"path": "SKILL.md", "hash": bytesHash([]byte("# Skill\n")), "size": 8}}
	for _, path := range []string{".DS_Store", "scripts/._check.sh", "__MACOSX/._SKILL.md", "Thumbs.db", "assets/ehthumbs.db", "desktop.ini", ".directory",
		".Spotlight-V100/Store-V2/index", ".Trashes/501/old.md", ".fseventsd/0001"} {
		files = append(files, Object{"path": path, "hash": bytesHash([]byte(path)), "size": len(path), "executable": path == ".DS_Store"})
	}
	skill := Object{"kind": "skill", "source": "shared", "logicalPath": "release-check", "resourceId": newID(), "deleted": false, "files": files}
	if err := validateResource(skill); err != nil {
		t.Fatalf("a skill with metadata: %v", err)
	}
	skill["files"] = append(files, Object{"path": "Icon\r", "hash": bytesHash(nil), "size": 0})
	if validateResource(skill) == nil {
		t.Fatal("a path with a carriage return was accepted")
	}
}
