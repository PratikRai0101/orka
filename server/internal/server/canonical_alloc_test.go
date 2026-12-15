package server

import (
	"fmt"
	"testing"
)

func TestCanonicalReducesHeapAllocations(t *testing.T) {
	payload := Object{}
	items := make([]any, 50)
	for i := 0; i < 50; i++ {
		items[i] = fmt.Sprintf("item-%d", i)
		payload[fmt.Sprintf("field_%03d", i)] = Object{
			"name":  fmt.Sprintf("value-%d", i),
			"count": float64(i),
			"tags":  []string{"alpha", "beta", "gamma"},
		}
	}
	payload["items"] = items

	allocs := testing.AllocsPerRun(20, func() {
		_ = Canonical(payload)
	})
	t.Logf("Canonical allocations per run: %.1f", allocs)
	// Before using strings.Builder, this does ~1700+ allocations per call.
	if allocs > 900 {
		t.Fatalf("Canonical performed %.0f allocations; expected <= 900", allocs)
	}
}
