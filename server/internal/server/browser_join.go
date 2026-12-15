package server

import (
	"context"
	"crypto/subtle"
	"errors"
	"net/http"
	"strconv"
	"strings"
	"time"
)

// browserJoinAvailable reports whether people can accept an invite in a
// browser: on the Dashboard, which joins through the bridge, or on the API's
// own invite page.
func (a *API) browserJoinAvailable() bool {
	return a.Settings.dashboardBridgeEnabled() || a.invitePageJoins()
}

// invitePageJoins reports whether the API's invite page signs people in with
// a password and joins them: on a server without the Dashboard, whose invite
// links the API serves itself.
func (a *API) invitePageJoins() bool {
	return a.Settings.DashboardURL == "" && a.Settings.PublicURL != "" && a.Settings.Password && (a.AuthURL != "" || a.selfHostedSignIn != nil)
}

// join redeems an invite for user and describes the project it joined, or
// already belonged to. supported says the client shows resource permissions,
// and verifiedEmail returns the account's verified email for an invite sent
// to one.
func (a *API) join(ctx context.Context, user, token string, supported bool, verifiedEmail func() (string, error)) (Object, error) {
	var joined bool
	result, err := a.Store.transaction(ctx, func(q *Queries) any {
		project, added := a.Store.joinProject(q, user, token, supported, verifiedEmail)
		if project == nil {
			return nil
		}
		joined = added
		return a.joinedProject(q, user, text(project["id"]))
	})
	if err != nil {
		return nil, err
	}
	if joined {
		a.analytics.track(projectJoined, user, "", time.Now())
	}
	return object(result), nil
}

// joinedProject describes an active project user belongs to: its name, the
// seat's knowledge role, null until the project converts, and whether its
// Owner lets assistants reach it through Hosted MCP.
func (a *API) joinedProject(q *Queries, user, project string) Object {
	var configured []string
	if a.Settings.hostedMCP != nil {
		configured = a.Settings.hostedMCP.projectIDs
	}
	row := q.One(`select p.id,p.name,`+knowledgeRoleColumn+` as "knowledgeRole",coalesce(h.enabled,p.id=any($3::text[]::uuid[]),false) as "hostedMcpEnabled"
		from orka.projects p join orka.members m on m.project_id=p.id and m.user_id=$2
		left join orka.hosted_mcp_project_access h on h.project_id=p.id
		where p.id=$1 and p.archived_at is null and p.deleted_at is null`, project, user, configured)
	if row != nil {
		row["hostedMcpEnabled"] = a.Settings.hostedMCP != nil && flag(row["hostedMcpEnabled"])
	}
	return row
}

const (
	inviteSessionCookie   = "orka_join"
	inviteSessionLifetime = 10 * time.Minute
)

// inviteSession is the account signed in on one invite's page, and the
// invite's project. Only a verified email can accept an invite sent to it.
type inviteSession struct {
	user, email, project string
	verified             bool
}

// readInviteSession reads the page's sign-in cookie, which works only for
// this invite and only for ten minutes.
func (a *API) readInviteSession(r *http.Request, token string) inviteSession {
	cookie, err := r.Cookie(inviteSessionCookie)
	if err != nil {
		return inviteSession{}
	}
	payload, ok := a.verifySelfHostedToken("join:"+token, cookie.Value)
	parts := strings.Split(payload, "\t")
	if !ok || len(parts) != 5 || !validUUID(parts[0]) || !validUUID(parts[3]) {
		return inviteSession{}
	}
	if expires, err := strconv.ParseInt(parts[4], 10, 64); err != nil || time.Now().Unix() >= expires {
		return inviteSession{}
	}
	return inviteSession{user: parts[0], email: parts[1], verified: parts[2] == "verified", project: parts[3]}
}

func (a *API) signInviteSession(token string, session inviteSession) string {
	verified := ""
	if session.verified {
		verified = "verified"
	}
	expires := strconv.FormatInt(time.Now().Add(inviteSessionLifetime).Unix(), 10)
	return a.signSelfHostedToken("join:"+token, strings.Join([]string{session.user, session.email, verified, session.project, expires}, "\t"))
}

// verifiedEmail is the session's email for an invite sent to one, or "" when
// the account service has not verified it.
func (s inviteSession) verifiedEmail() (string, error) {
	if !s.verified {
		return "", nil
	}
	email, _ := normalizeInvitationEmail(s.email)
	return email, nil
}

// browserJoinPage serves an invite page that signs a person in with their
// password and joins them, on a server without the Dashboard. Like the
// Hosted MCP consent page, its forms post to the page itself, which refuses
// other origins, and joining needs a proof of the signed-in account. Like the
// Dashboard, the page shows the role an invite gives, so it joins projects
// with resource permissions. A desktop too old for them still can't use one.
func (a *API) browserJoinPage(w http.ResponseWriter, r *http.Request, token string) error {
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return err
	}
	path := "/join/" + token
	if r.Method == http.MethodPost {
		if header := r.Header.Get("Origin"); header != "" && header != origin {
			return writeInvitePage(w, 403, "Request denied", "Open the invite link again to join.", "", true)
		}
		if !hostedMCPForm(w, r) {
			return writeInvitePage(w, 400, "Invalid request", "Open the invite link again to join.", "", true)
		}
	}
	var invite storedInvite
	if _, err := a.Store.read(r.Context(), func(q *Queries) any {
		invite = a.Store.storedInvite(q, token)
		return nil
	}); err != nil {
		return err
	}
	session := a.readInviteSession(r, token)
	notice, status := "", 200
	if r.Method == http.MethodPost {
		switch action := r.PostForm.Get("action"); {
		case action == "signout":
			setSelfHostedCookie(w, origin, inviteSessionCookie, path, "", -1)
			http.Redirect(w, r, path, http.StatusSeeOther)
			return nil
		case invite.unavailable() != "":
			// Nobody signs in or joins with an unusable invite. The page says why.
		case action == "signin":
			user, email, verified, err := a.selfHostedPasswordSignIn(r, strings.TrimSpace(r.PostForm.Get("email")), r.PostForm.Get("password"))
			if err != nil {
				notice = signInNotice(err)
				break
			}
			value := a.signInviteSession(token, inviteSession{user: user, email: email, verified: verified, project: invite.Project})
			setSelfHostedCookie(w, origin, inviteSessionCookie, path, value, int(inviteSessionLifetime.Seconds()))
			http.Redirect(w, r, path, http.StatusSeeOther)
			return nil
		case action == "join":
			proof := a.signSelfHostedToken("accept:"+token, session.user)
			if session.user == "" || subtle.ConstantTimeCompare([]byte(r.PostForm.Get("proof")), []byte(proof)) != 1 {
				notice, status, session = "Sign in again to join.", 403, inviteSession{}
				setSelfHostedCookie(w, origin, inviteSessionCookie, path, "", -1)
				break
			}
			_, err := a.join(r.Context(), session.user, token, true, session.verifiedEmail)
			var refused *HTTPError
			if errors.As(err, &refused) {
				notice, status = refused.Message, refused.Status
				break
			}
			if err != nil {
				return err
			}
			http.Redirect(w, r, path, http.StatusSeeOther)
			return nil
		}
	}
	if session.user != "" {
		var joined Object
		if _, err := a.Store.read(r.Context(), func(q *Queries) any {
			joined = a.joinedProject(q, session.user, session.project)
			return nil
		}); err != nil {
			return err
		}
		if joined != nil {
			return writeInvitePage(w, 200, "You’re a member of "+text(joined["name"]), "Signed in as "+session.email+".", a.joinedContent(path, joined), true)
		}
	}
	if reason := invite.unavailable(); reason != "" {
		return writeInvitePage(w, 410, "Invite unavailable", reason, "", true)
	}
	content := ""
	if notice != "" {
		content = `<p class="err" role="alert">` + escapeHTML(notice) + `</p>`
	}
	if session.user == "" {
		content += `<form method="post" action="` + path + `"><label for="email">Email</label><input id="email" name="email" type="email" required autocomplete="username"><label for="password">Password</label><input id="password" name="password" type="password" required autocomplete="current-password"><button type="submit" name="action" value="signin">Sign in</button></form>`
		return writeInvitePage(w, status, "Join "+invite.Name, "Sign in with your account on this Orka server to join in your browser.", content+a.inviteAppContent(token, true), true)
	}
	if role := invite.KnowledgeRole; role != "" {
		content += `<p>You’ll join as a ` + escapeHTML(role) + `: ` + knowledgeRoleAbilities[role] + `</p>`
	}
	content += `<form method="post" action="` + path + `"><input type="hidden" name="proof" value="` + escapeHTML(a.signSelfHostedToken("accept:"+token, session.user)) + `"><button type="submit" name="action" value="join">Join project</button></form>` +
		`<form method="post" action="` + path + `"><button type="submit" name="action" value="signout" class="secondary">Use another account</button></form>`
	return writeInvitePage(w, status, "Join "+invite.Name, "Signed in as "+session.email+".", content+a.inviteAppContent(token, true), true)
}

// knowledgeRoleAbilities says what a seat of each knowledge role can do.
var knowledgeRoleAbilities = map[string]string{
	"contributor": "you can read what the team shares and publish to it.",
	"consumer":    "you can read what the team shares.",
}

// joinedContent tells a member what they can do in the project, and whether
// their assistants can reach it.
func (a *API) joinedContent(path string, project Object) string {
	content := ""
	if role := text(project["knowledgeRole"]); role != "" {
		content = `<p>You’re a ` + escapeHTML(role) + `: ` + knowledgeRoleAbilities[role] + `</p>`
	}
	switch {
	case a.Settings.hostedMCP == nil:
	case flag(project["hostedMcpEnabled"]):
		content += `<p>Assistants can reach this project. To use it from an assistant you’ve connected, choose it for that connection in <a href="` + hostedMCPManagePath + `">Hosted MCP connections</a>, or connect the assistant again and select it.</p>`
	default:
		content += `<p>Assistants can’t reach this project yet. Ask the project’s Owner to turn on assistant access.</p>`
	}
	return content + `<p class="hint">Project ID: ` + escapeHTML(text(project["id"])) + `</p>` +
		`<form method="post" action="` + path + `"><button type="submit" name="action" value="signout" class="secondary">Sign out</button></form>`
}
