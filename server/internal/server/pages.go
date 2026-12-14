package server

import (
	"embed"
	"html"
	"net/http"
	"net/url"
	"regexp"
	"strings"
)

//go:embed templates/*.html
var pageFiles embed.FS

func renderPage(name string, values map[string]string) []byte {
	data, _ := pageFiles.ReadFile("templates/" + name)
	page := string(data)
	for key, value := range values {
		page = strings.ReplaceAll(page, "{{"+key+"}}", value)
	}
	return []byte(page)
}

var invitePath = regexp.MustCompile(`^/join/([a-f0-9]{48})$`)
var inviteToken = regexp.MustCompile(`^[a-f0-9]{48}$`)

func (a *API) invitePage(w http.ResponseWriter, r *http.Request) error {
	dashboard := fromDashboard(r)
	joins := !dashboard && a.invitePageJoins()
	methods := []string{http.MethodGet, http.MethodHead}
	if joins {
		methods = append(methods, http.MethodPost)
	}
	title, description, content, status := "Invite unavailable", inviteUsed, "", 200
	if !includes(methods, r.Method) {
		status = 405
		w.Header().Set("Allow", strings.Join(methods, ", "))
		description = "Open the original project invite in your browser."
	} else {
		parts := invitePath.FindStringSubmatch(r.URL.Path)
		if len(parts) != 2 || r.URL.RawQuery != "" {
			status = 400
			description = "This invite link is invalid. Ask the project owner for a new invite."
		} else {
			if !dashboard && a.Settings.DashboardURL != "" {
				http.Redirect(w, r, a.Settings.DashboardURL+r.URL.Path, http.StatusTemporaryRedirect)
				return nil
			}
			if joins {
				return a.browserJoinPage(w, r, parts[1])
			}
			var invite storedInvite
			_, err := a.Store.read(r.Context(), func(q *Queries) any {
				invite = a.Store.storedInvite(q, parts[1])
				return nil
			})
			if err != nil {
				return err
			}
			if reason := invite.unavailable(); reason != "" {
				status, description = 410, reason
			} else {
				if dashboard {
					_, err := w.Write(jsonBytes(Object{"projectName": invite.Name, "projectId": invite.Project,
						"inviterName": choose(invite.InviterName != "", invite.InviterName, nil), "serviceOrigin": a.Settings.PublicURL}))
					return err
				}
				title = "Join " + invite.Name
				description = "Join in the Orka app to sign in, review what to share from this Mac, and join the project."
				content = a.inviteAppContent(parts[1], false)
			}
		}
	}
	if dashboard {
		return &HTTPError{Status: status, Message: description}
	}
	return writeInvitePage(w, status, title, description, content, joins)
}

// inviteAppContent opens the invite in the Orka app and shows the link to
// paste there. With secondary, the app is the other way to join.
func (a *API) inviteAppContent(token string, secondary bool) string {
	desktop := "orka://join/" + token + "?" + url.Values{"server": []string{a.Settings.PublicURL}}.Encode()
	browser := a.Settings.PublicURL + "/join/" + token
	link := `<a class="button" href="` + escapeHTML(desktop) + `">Join project</a><p>Don’t have Orka? Install it on your Mac, then return to this page.</p>`
	if secondary {
		link = `<p>Or join in the Orka app, where you can also choose what to share from this Mac.</p><a class="button secondary" href="` + escapeHTML(desktop) + `">Open in Orka</a>`
	}
	return link + `<label for="invite">Invite link</label><textarea id="invite" rows="3" readonly spellcheck="false">` + escapeHTML(browser) + `</textarea><p class="hint">If Orka doesn’t open, copy this link and paste it into Join project in the app. Invites work once and expire after 24 hours.</p><p class="hint">Service: ` + escapeHTML(a.Settings.PublicURL) + `</p>`
}

// writeInvitePage writes an invite page. A page that signs people in and
// joins them posts its forms to itself, so it sends only its origin as the
// referrer: the browser then keeps the Origin header of those posts, and the
// invite link never leaves the page. Other invite pages send no referrer.
func writeInvitePage(w http.ResponseWriter, status int, title, description, content string, joins bool) error {
	referrer, formAction := "no-referrer", "'none'"
	if joins {
		referrer, formAction = "strict-origin", "'self'"
	}
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Referrer-Policy", referrer)
	w.Header().Set("X-Robots-Tag", "noindex, nofollow, noarchive")
	w.Header().Set("Content-Security-Policy", "default-src 'none'; style-src 'unsafe-inline'; base-uri 'none'; form-action "+formAction+"; frame-ancestors 'none'")
	w.WriteHeader(status)
	_, err := w.Write(renderPage("invite.html", map[string]string{"TITLE": escapeHTML(title), "DESCRIPTION": escapeHTML(description), "CONTENT": content, "REFERRER": referrer}))
	return err
}

func escapeHTML(s string) string {
	return strings.ReplaceAll(strings.ReplaceAll(html.EscapeString(s), "&#34;", "&quot;"), "&#39;", "&#039;")
}
