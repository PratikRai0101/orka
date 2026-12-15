//go:build orka_managed

package server

import (
	"errors"
	"io/fs"
	"net/mail"
	"net/url"
	"os"
	"strings"
	"testing"
)

// staffFileExists reports whether this is Orka Cloud's own source: the public
// export leaves staff_managed.go out.
func staffFileExists() bool {
	_, err := os.Stat("staff_managed.go")
	return !errors.Is(err, fs.ErrNotExist)
}

func TestManagedBuildFromPublicSourceHasNoStaffDetails(t *testing.T) {
	if staffFileExists() {
		t.Skip("Orka Cloud's own source has the staff details")
	}
	assertNoStaffDetails(t)
}

// The checks describe the values without repeating them: they stay in
// staff_managed.go, which the public export leaves out.
func TestManagedBuildHasStaffDetails(t *testing.T) {
	if !staffFileExists() {
		t.Skip("the public source has no Orka Cloud staff details")
	}
	if email, err := normalizeInvitationEmail(managedAdminEmail); err != nil || email != managedAdminEmail {
		t.Error("the Dashboard owner must be a lowercase email address")
	}
	if from, err := mail.ParseAddress(welcomeFrom); err != nil || from.Name == "" {
		t.Error("the welcome sender must be a named email address")
	}
	if replyTo, err := mail.ParseAddress(welcomeReplyTo); err != nil || replyTo.Name != "" || replyTo.Address != welcomeReplyTo {
		t.Error("the welcome reply-to must be a bare email address")
	}
	if call, err := url.Parse(welcomeCallURL); err != nil || call.Scheme != "https" || call.Host == "" || call.Path == "" {
		t.Error("the welcome booking link must be an https URL")
	}
	for _, name := range []string{welcomeSenderName, welcomeCofounderName} {
		if name == "" || strings.ContainsAny(name, " <>@") {
			t.Error("the welcome email's names must be first names")
		}
	}

	api := NewAPI(nil, AuthSettings{Mode: "cloud", EmailProvider: "resend"}, "")
	api.Environment = map[string]string{"RESEND_API_KEY": "re_fixture"}
	if !api.welcomeEnabled() {
		t.Error("the managed build sends no welcome email")
	}
	if dashboardPermissionsForEmail(&Queries{}, managedAdminEmail) != dashboardOwnerPermissions {
		t.Error("the managed build has no Dashboard owner")
	}
}
