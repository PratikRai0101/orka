package server

import "testing"

// assertNoStaffDetails checks a build without Orka Cloud's staff details: it has
// no Dashboard owner and sends no welcome email.
func assertNoStaffDetails(t *testing.T) {
	t.Helper()
	for name, value := range map[string]string{
		"managedAdminEmail":    managedAdminEmail,
		"welcomeFrom":          welcomeFrom,
		"welcomeReplyTo":       welcomeReplyTo,
		"welcomeCallURL":       welcomeCallURL,
		"welcomeSenderName":    welcomeSenderName,
		"welcomeCofounderName": welcomeCofounderName,
	} {
		if value != "" {
			t.Errorf("the build sets %s", name)
		}
	}
	api := NewAPI(nil, AuthSettings{Mode: "cloud", EmailProvider: "resend"}, "")
	api.Environment = map[string]string{"RESEND_API_KEY": "re_fixture"}
	if api.welcomeEnabled() {
		t.Error("the build sends a welcome email")
	}
	if dashboardPermissionsForEmail(&Queries{}, "") != dashboardNoPermissions || flag(api.dashboardAccessState("", dashboardNoPermissions)["owner"]) {
		t.Error("an account without an email owns the Dashboard")
	}
}
