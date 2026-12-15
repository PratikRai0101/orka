//go:build !orka_managed

package server

import "testing"

func TestPublicBuildHasNoStaffDetails(t *testing.T) {
	assertNoStaffDetails(t)
}
