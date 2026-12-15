package server

import (
	"strings"
	"testing"
)

func TestArtifactZIPPathRejectsCanonicalNameCollisions(t *testing.T) {
	for _, pair := range [][2]string{
		{"assets/re\u0301sume\u0301.md", "assets/résumé.md"},
		{"assets/σ.md", "assets/ς.md"},
		{"assets/strasse.md", "assets/straße.md"},
	} {
		paths := make(map[string]bool)
		if !addArtifactZIPPath(paths, pair[0]) || addArtifactZIPPath(paths, pair[1]) {
			t.Fatalf("filenames %q and %q must not resolve to the same extracted file", pair[0], pair[1])
		}
	}
}

func TestSessionDownloadSeparatesMarkdownTurns(t *testing.T) {
	messages := []SessionMessage{
		{Role: "user", Text: "before\r\n```sh\runfinished"},
		{Role: "assistant", Text: "**next turn**\n\n  preserved indentation"},
	}
	want := "# Session\n\n## User\n\n> before\n> ```sh\n> unfinished\n\n## Assistant\n\n> **next turn**\n> \n>   preserved indentation\n"
	if got := string(sessionArtifactMarkdown("Session", messages)); got != want {
		t.Fatalf("session Markdown = %q", got)
	}
}

func TestSessionDownloadPreservesNewlineHeavyReadableMessages(t *testing.T) {
	message := strings.Repeat("x\n", 1_200_000)
	got := string(sessionArtifactMarkdown("Session", []SessionMessage{{Role: "user", Text: message}}))
	if strings.Count(got, "> x\n") != 1_200_000 {
		t.Fatalf("session Markdown dropped lines from a readable turn")
	}
}
