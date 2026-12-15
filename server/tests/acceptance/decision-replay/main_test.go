package main

import (
	"strings"
	"testing"
)

func TestMissingVersionsCannotScoreAsEmptyText(t *testing.T) {
	for _, input := range []string{
		`{"acceptable":[""]}`,
		`{"base":"","current":null,"incoming":"","acceptable":[""]}`,
		`{"base":"","current":"","incoming":""}`,
		`{"base":"","current":"","incoming":"","acceptable":[null]}`,
	} {
		if _, err := score(strings.NewReader(input), nil, true); err == nil {
			t.Fatal("accepted an input with a missing version or reference")
		}
	}
	result, err := score(strings.NewReader(`{"base":"","current":"","incoming":"","acceptable":[""]}`), nil, true)
	if err != nil || result.CorrectAutomatic != 1 || result.ProviderBatches != 0 {
		t.Fatalf("explicit empty documents should match locally: %+v, %v", result, err)
	}
}
