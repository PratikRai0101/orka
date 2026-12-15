package server

import (
	"net/http"
	"slices"
	"testing"
)

func TestSkillIntakeMergesIndependentFiles(t *testing.T) {
	for _, queued := range []bool{false, true} {
		name := "direct"
		if queued {
			name = "queued"
		}
		t.Run(name, func(t *testing.T) {
			f := newCLIFixture(t, "cloud")
			device := f.desktop(f.alice, "Workstation")
			id := newID()
			push := "/v2/sync/push?intake=1"
			file := func(path, contents string, executable bool) Object {
				entry := f.upload(f.alice, f.project, path, contents, 200)
				entry["executable"] = executable
				return entry
			}
			change := func(revision int64, title string, entries ...Object) Object {
				input := cliChange(f.project, device, cliResource("skill", id, nil))
				input["baseRevision"] = revision
				object(input["resource"])["files"], object(input["resource"])["title"] = values(entries), title
				return input
			}
			root := file("SKILL.md", "# Team skill\n", false)
			doc := file("references/checklist.md", "Original review checklist", false)
			script := file("scripts/check.sh", "#!/bin/sh\nprintf 'original'", true)
			initial := eventRevision(f.call(http.MethodPost, push, f.alice, change(0, "Team skill", root, doc, script), 200))
			if initial == 0 {
				t.Fatal("initial skill publication lost its event")
			}

			updatedDoc := file("references/checklist.md", "Attest a fresh build", false)
			updatedScript := file("scripts/check.sh", "#!/bin/sh\nprintf 'reviewed'", true)
			branch := change(initial, "Team skill", updatedScript, doc, root)
			if queued {
				expectSummary(t, "independent skill branch", f.call(http.MethodPost, queuePush, f.alice, branch, 202), intakeQueued, nil)
			}
			current := eventRevision(f.call(http.MethodPost, push, f.alice, change(initial, "Current title", root, updatedDoc, script), 200))
			if queued {
				f.processQueuedIntake(true)
				expectSummary(t, "merged worker receipt", f.call(http.MethodPost, queuePush, f.alice, branch, 200), intakeMerged, nil)
			} else {
				legacy := merge(branch, Object{"id": newID()})
				f.call(http.MethodPost, "/v2/sync/push", f.alice, legacy, http.StatusConflict)
			}
			answer := f.call(http.MethodPost, push, f.alice, branch, 200)
			expectSummary(t, "merged publication", answer, intakeMerged, nil)
			published := object(field(answer["event"], "resource"))
			files := fileMap(published)
			if eventRevision(answer) != current+1 || published["title"] != "Current title" ||
				files["references/checklist.md"]["hash"] != updatedDoc["hash"] ||
				files["scripts/check.sh"]["hash"] != updatedScript["hash"] ||
				files["scripts/check.sh"]["executable"] != true ||
				!slices.EqualFunc(array(published["files"]), []any{root, updatedDoc, updatedScript}, func(a, b any) bool {
					return Canonical(a) == Canonical(b)
				}) {
				t.Fatalf("merged skill did not preserve both branches and exact executable bytes: %v", published)
			}
			if replay := f.call(http.MethodPost, push, f.alice, branch, 200); Canonical(replay) != Canonical(answer) {
				t.Fatalf("publication retry changed its event: %v", replay)
			}

			// Changing the mode and changing the bytes of that same script
			// is a conflict. The server never synthesizes their combination.
			noExec := merge(script, Object{"executable": false})
			overlap := change(initial, "Team skill", root, doc, noExec)
			if queued {
				expectSummary(t, "overlapping skill branch", f.call(http.MethodPost, queuePush, f.alice, overlap, 202), intakeQueued, nil)
				f.processQueuedIntake(true)
				expectSummary(t, "overlapping worker receipt", f.call(http.MethodPost, queuePush, f.alice, overlap, 200), intakeRejected, skillMergeConflict)
			} else {
				conflict := f.call(http.MethodPost, push, f.alice, overlap, http.StatusConflict)
				if conflict["code"] != skillMergeConflict || !slices.Equal(stringsOf(conflict["paths"]), []string{"scripts/check.sh"}) {
					t.Fatalf("overlap did not report the conflicting path: %v", conflict)
				}
			}
			if row := f.row("select revision from orka.resources where project_id=$1 and id=$2", f.project, id); number(row["revision"]) != eventRevision(answer) {
				t.Fatal("a conflicting package replaced the accepted version")
			}
			staleDelete := change(initial, "Team skill")
			object(staleDelete["resource"])["deleted"] = true
			f.call(http.MethodPost, push, f.alice, staleDelete, http.StatusConflict)
		})
	}
}

func TestSkillIntakeValidatesCombinedDirectoryAndLinks(t *testing.T) {
	f := newCLIFixture(t, "cloud")
	device := f.desktop(f.alice, "Workstation")
	id := newID()
	const push = "/v2/sync/push?intake=1"
	change := func(revision int64, files ...Object) Object {
		input := cliChange(f.project, device, cliResource("skill", id, nil))
		input["baseRevision"] = revision
		object(input["resource"])["files"] = values(files)
		return input
	}
	root := f.upload(f.alice, f.project, "SKILL.md", "# Team skill\n", 200)
	doc := f.upload(f.alice, f.project, "references/guide.md", "This file can be removed.", 200)
	initial := eventRevision(f.call(http.MethodPost, push, f.alice, change(0, root, doc), 200))
	prefix := f.upload(f.alice, f.project, "docs", "A standalone file", 200)
	current := eventRevision(f.call(http.MethodPost, push, f.alice, change(initial, root, prefix), 200))
	nested := f.upload(f.alice, f.project, "Docs/index.md", "An independent nested file", 200)
	if result := f.call(http.MethodPost, push, f.alice, change(initial, root, doc, nested), http.StatusConflict); result["code"] != skillMergeConflict {
		t.Fatalf("file/directory collision was not caught: %v", result)
	}
	missingLink := f.upload(f.alice, f.project, "SKILL.md", "# Team skill\n[Guide](references/guide.md)\n", 200)
	if result := f.call(http.MethodPost, push, f.alice, change(initial, missingLink, doc), http.StatusConflict); result["code"] != skillMergeConflict {
		t.Fatalf("a link to a file independently removed by another writer was accepted: %v", result)
	}
	if row := f.row("select revision from orka.resources where project_id=$1 and id=$2", f.project, id); number(row["revision"]) != current {
		t.Fatal("invalid combined package replaced the accepted version")
	}
}

// Operating-system metadata is no part of a skill. The server still accepts
// and stores what older apps upload with a skill folder, but a merge leaves it
// out of all three versions, and an upload that changes only metadata stores
// nothing.
func TestSkillIntakeLeavesOutOSMetadata(t *testing.T) {
	for _, queued := range []bool{false, true} {
		name := "direct"
		if queued {
			name = "queued"
		}
		t.Run(name, func(t *testing.T) {
			f := newCLIFixture(t, "cloud")
			device := f.desktop(f.alice, "Workstation")
			id := newID()
			const push = "/v2/sync/push?intake=1"
			file := func(path, contents string) Object { return f.upload(f.alice, f.project, path, contents, 200) }
			change := func(revision int64, files ...Object) Object {
				input := cliChange(f.project, device, cliResource("skill", id, nil))
				input["baseRevision"] = revision
				object(input["resource"])["files"] = values(files)
				return input
			}
			stored := func() []any {
				return array(field(f.row("select payload from orka.resources where project_id=$1 and id=$2", f.project, id)["payload"], "files"))
			}
			same := func(a, b any) bool { return Canonical(a) == Canonical(b) }

			root, guide := file("SKILL.md", "# Team skill\n"), file("references/guide.md", "Original guide\n")
			metadata := []Object{file(".DS_Store", "base"), file("references/._guide.md", "AppleDouble"), file("__MACOSX/._SKILL.md", "zip"),
				file("Thumbs.db", "thumbnails"), file("desktop.ini", "[.ShellClassInfo]"), file(".directory", "[Desktop Entry]"),
				file(".Spotlight-V100/Store-V2/index", "spotlight"), file(".Trashes/501/old.md", "trash"), file(".fseventsd/0001", "events")}
			initial := eventRevision(f.call(http.MethodPost, push, f.alice, change(0, append([]Object{root, guide}, metadata...)...), 200))
			if files := stored(); initial == 0 || len(files) != 2+len(metadata) {
				t.Fatalf("an older app's upload with metadata wasn't stored as sent: %v", files)
			}

			// An upload based on the current revision whose metadata alone
			// differs is dropped, and the stored revision keeps its own.
			moved := change(initial, root, guide, file(".DS_Store", "icons moved"))
			expectSummary(t, "a metadata-only upload", f.call(http.MethodPost, push, f.alice, moved, 200), intakeDropped, reasonUnchanged)
			if files := stored(); len(files) != 2+len(metadata) || !slices.ContainsFunc(files, func(file any) bool { return same(file, metadata[0]) }) {
				t.Fatalf("a metadata-only upload changed the stored skill: %v", files)
			}

			// Each version's .DS_Store differs from the others', and each
			// version edits another file, so only the metadata overlaps.
			editedRoot, editedGuide := file("SKILL.md", "# Team skill, revised\n"), file("references/guide.md", "Revised guide\n")
			branch := change(initial, editedRoot, guide, file(".DS_Store", "incoming"), file("scripts/._check.sh", "incoming"))
			if queued {
				expectSummary(t, "the stale branch", f.call(http.MethodPost, queuePush, f.alice, branch, 202), intakeQueued, nil)
			}
			current := eventRevision(f.call(http.MethodPost, push, f.alice, change(initial, root, editedGuide, file(".DS_Store", "current")), 200))
			if queued {
				f.processQueuedIntake(true)
				expectSummary(t, "the worker's receipt", f.call(http.MethodPost, queuePush, f.alice, branch, 200), intakeMerged, nil)
			}
			answer := f.call(http.MethodPost, push, f.alice, branch, 200)
			expectSummary(t, "the merged publication", answer, intakeMerged, nil)
			published := object(field(answer["event"], "resource"))
			if eventRevision(answer) != current+1 || !slices.EqualFunc(array(published["files"]), []any{editedRoot, editedGuide}, same) ||
				!slices.EqualFunc(stored(), []any{editedRoot, editedGuide}, same) {
				t.Fatalf("the merge kept metadata or lost an edit: %v", published)
			}
		})
	}
}

// A stale upload that changes nothing since its base, or only metadata,
// merges into what was published since. Saving that would only repeat the
// current revision, so it is dropped as unchanged, as the same upload based
// on the current revision is.
func TestMergedSkillUploadsThatChangeNothingAreDropped(t *testing.T) {
	for _, queued := range []bool{false, true} {
		name := "direct"
		if queued {
			name = "queued"
		}
		t.Run(name, func(t *testing.T) {
			f := newCLIFixture(t, "cloud")
			device := f.desktop(f.alice, "Workstation")
			id := newID()
			const push = "/v2/sync/push?intake=1"
			file := func(path, contents string) Object { return f.upload(f.alice, f.project, path, contents, 200) }
			change := func(revision int64, files ...Object) Object {
				input := cliChange(f.project, device, cliResource("skill", id, nil))
				input["baseRevision"] = revision
				object(input["resource"])["files"] = values(files)
				return input
			}
			root := file("SKILL.md", "# Team skill\n")
			base := eventRevision(f.call(http.MethodPost, push, f.alice, change(0, root), 200))
			current := eventRevision(f.call(http.MethodPost, push, f.alice, change(base, file("SKILL.md", "# Team skill, revised\n")), 200))
			for _, upload := range []struct {
				what  string
				input Object
			}{
				{"a metadata-only upload", change(base, root, file(".DS_Store", "Finder"))},
				{"an identical upload", change(base, root)},
			} {
				if queued {
					expectSummary(t, upload.what, f.call(http.MethodPost, queuePush, f.alice, upload.input, 202), intakeQueued, nil)
					f.processQueuedIntake(true)
					expectSummary(t, upload.what, f.call(http.MethodPost, queuePush, f.alice, upload.input, 200), intakeDropped, reasonUnchanged)
				} else {
					expectSummary(t, upload.what, f.call(http.MethodPost, push, f.alice, upload.input, 200), intakeDropped, reasonUnchanged)
				}
			}
			stored := object(f.row("select payload from orka.resources where project_id=$1 and id=$2", f.project, id)["payload"])
			if number(stored["revision"]) != current {
				t.Fatalf("a stale upload that changed nothing published revision %v over %d", stored["revision"], current)
			}
		})
	}
}
