package server

import "testing"

func TestWelcomeFirstName(t *testing.T) {
	for _, tc := range []struct {
		label    string
		metadata Object
		want     string
	}{
		{"full name before name", Object{"full_name": "  Ada Lovelace  ", "name": "Augusta"}, "Ada"},
		{"single name", Object{"name": "Björk"}, "Björk"},
		{"email in full name", Object{"full_name": "member+work@example.test"}, ""},
		{"email falls through to name", Object{"full_name": "me@example.test", "name": "María García"}, "María"},
		{"login in real name field", Object{"name": "SomeLogin", "preferred_username": "somelogin"}, ""},
		{"handle with at sign", Object{"name": "@somelogin"}, ""},
		{"handle falls through to name", Object{"full_name": "SOMELOGIN", "user_name": "@someLogin", "name": "Ada"}, "Ada"},
		{"real first name also used as login", Object{"full_name": "Ada Lovelace", "user_name": "ada"}, "Ada"},
		{"only login metadata", Object{"user_name": "someone"}, ""},
	} {
		t.Run(tc.label, func(t *testing.T) {
			if got := welcomeFirstName(tc.metadata); got != tc.want {
				t.Errorf("welcomeFirstName() = %q, want %q", got, tc.want)
			}
		})
	}
}
