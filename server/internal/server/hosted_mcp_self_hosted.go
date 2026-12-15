package server

import (
	"crypto/hmac"
	"crypto/sha256"
	"crypto/subtle"
	"encoding/base64"
	"encoding/hex"
	"errors"
	"fmt"
	"html"
	"io"
	"net/http"
	"net/url"
	"slices"
	"strings"
	"time"
)

const (
	selfHostedConsentCookie   = "orka_hosted_consent"
	selfHostedManageCookie    = "orka_hosted_manage"
	selfHostedMCPProjectLimit = 100
)

func (a *API) selfHostedSignInAccount(r *http.Request, email, password string) (string, string, error) {
	id, resolvedEmail, _, err := a.selfHostedPasswordSignIn(r, email, password)
	return id, resolvedEmail, err
}

// selfHostedPasswordSignIn signs in through the account service and returns
// the account, its email and whether that email is verified. It sends the
// client's address, so the service limits attempts per client, and refuses
// too many with 429. The test hook's accounts count as verified.
func (a *API) selfHostedPasswordSignIn(r *http.Request, email, password string) (string, string, bool, error) {
	if a.selfHostedSignIn != nil {
		id, resolvedEmail, err := a.selfHostedSignIn(r.Context(), email, password)
		return id, resolvedEmail, err == nil, err
	}
	if a.AuthURL == "" {
		return "", "", false, &HTTPError{Status: 503, Message: "Authentication service unavailable"}
	}
	body := jsonBytes(Object{"email": email, "password": password})
	headers := http.Header{"Content-Type": {"application/json"}, "X-Orka-Client-IP": {authClientIP(r, a.Settings)}}
	response, err := requestHTTP(r.Context(), http.MethodPost, strings.TrimSuffix(a.AuthURL, "/")+"/token?grant_type=password", body, headers, 10*time.Second)
	if err != nil {
		return "", "", false, err
	}
	defer response.Body.Close()
	switch {
	case response.StatusCode == http.StatusTooManyRequests:
		return "", "", false, &HTTPError{Status: 429, Message: "Too many sign-in attempts"}
	case response.StatusCode >= 500:
		return "", "", false, &HTTPError{Status: 503, Message: "Authentication service unavailable"}
	case response.StatusCode < 200 || response.StatusCode >= 300:
		return "", "", false, &HTTPError{Status: 401, Message: "Invalid email or password"}
	}
	data, err := io.ReadAll(io.LimitReader(response.Body, 1_000_000))
	if err != nil {
		return "", "", false, err
	}
	raw, err := decode(data)
	if err != nil {
		return "", "", false, err
	}
	userObj := object(field(raw, "user"))
	id := text(userObj["id"])
	resolvedEmail := text(userObj["email"])
	if !validUUID(id) {
		return "", "", false, &HTTPError{Status: 401, Message: "Invalid email or password"}
	}
	// Only the email the service returns can be verified, never the one typed.
	verified := resolvedEmail != "" && text(userObj["email_confirmed_at"]) != ""
	if resolvedEmail == "" {
		resolvedEmail = email
	}
	return id, resolvedEmail, verified, nil
}

// signInNotice tells a person why their password sign-in on one of the API's
// pages failed: a wrong email or password, too many attempts from their
// address, or an account service that didn't answer.
func signInNotice(err error) string {
	var refused *HTTPError
	switch {
	case errors.As(err, &refused) && refused.Status == http.StatusUnauthorized:
		return "Invalid email or password."
	case errors.As(err, &refused) && refused.Status == http.StatusTooManyRequests:
		return "Too many sign-in attempts. Wait a minute, then try again."
	default:
		return "Couldn’t reach the account service. Try again in a moment."
	}
}

func (a *API) signSelfHostedToken(purpose, payload string) string {
	mac := hmac.New(sha256.New, a.selfHostedConsentKey)
	mac.Write([]byte(purpose + "\n" + payload))
	sig := base64.RawURLEncoding.EncodeToString(mac.Sum(nil))
	return base64.RawURLEncoding.EncodeToString([]byte(payload)) + "." + sig
}

func (a *API) verifySelfHostedToken(purpose, raw string) (string, bool) {
	encoded, sig, ok := strings.Cut(raw, ".")
	if !ok || encoded == "" || sig == "" {
		return "", false
	}
	decoded, err := base64.RawURLEncoding.DecodeString(encoded)
	if err != nil {
		return "", false
	}
	expected := a.signSelfHostedToken(purpose, string(decoded))
	if subtle.ConstantTimeCompare([]byte(raw), []byte(expected)) != 1 {
		return "", false
	}
	return string(decoded), true
}

func setSelfHostedCookie(w http.ResponseWriter, origin, name, path, value string, maxAge int) {
	http.SetCookie(w, &http.Cookie{
		Name:     name,
		Value:    value,
		Path:     path,
		MaxAge:   maxAge,
		HttpOnly: true,
		SameSite: http.SameSiteLaxMode,
		Secure:   strings.HasPrefix(origin, "https://"),
	})
}

const selfHostedHTMLStyle = `body{font-family:-apple-system,BlinkMacSystemFont,sans-serif;background:#0d0d0e;color:#f3f3f4;margin:0;padding:32px 16px}main{max-width:460px;margin:0 auto;background:#161618;border:1px solid #2b2b30;border-radius:12px;padding:24px}h1{font-size:20px;margin:0 0 8px}p,label{font-size:14px;line-height:1.5;color:#b8b8be}input[type=email],input[type=password]{width:100%;box-sizing:border-box;padding:10px;border-radius:8px;border:1px solid #35353c;background:#0d0d0e;color:#f3f3f4;margin:6px 0 12px}fieldset{border:1px solid #2b2b30;border-radius:8px;padding:12px;margin:14px 0}legend{font-size:13px;color:#e4e4e7;padding:0 6px}.opt{display:flex;gap:8px;align-items:flex-start;margin:8px 0;color:#f3f3f4}.err{background:#34171a;border:1px solid #7f2932;color:#fca5a5;padding:10px 12px;border-radius:8px;margin:12px 0}.row{display:flex;gap:10px;margin-top:16px}button{padding:10px 14px;border-radius:8px;border:1px solid #3a3a42;background:#232328;color:#f3f3f4;font-weight:600;cursor:pointer}button.primary{background:#f3f3f4;color:#0d0d0e;border-color:#f3f3f4}button:disabled{opacity:.55;cursor:not-allowed}ul{list-style:none;padding:0;margin:12px 0}li{border:1px solid #2b2b30;border-radius:8px;padding:12px;margin-bottom:10px}summary{cursor:pointer;font-size:14px;color:#f3f3f4;margin:8px 0}`

func writeSelfHostedHTML(w http.ResponseWriter, status int, title, body, formActionOrigin string) (any, bool, error) {
	return writeSelfHostedHTMLPage(w, status, title, body, formActionOrigin, selfHostedHTMLStyle, false)
}

func writeSelfHostedHTMLPage(w http.ResponseWriter, status int, title, body, formActionOrigin, style string, embeddedImages bool) (any, bool, error) {
	w.Header().Set("Content-Type", "text/html; charset=utf-8")
	w.Header().Set("Cache-Control", "no-store")
	// Keep the same-origin form's Origin header without leaking the transaction URL.
	w.Header().Set("Referrer-Policy", "strict-origin")
	w.Header().Set("X-Robots-Tag", "noindex, nofollow, noarchive")
	formAction := "'self'"
	if formActionOrigin != "" {
		formAction += " " + formActionOrigin
	}
	policy := "default-src 'none'; style-src 'unsafe-inline'; form-action " + formAction + "; base-uri 'none'; frame-ancestors 'none'"
	if embeddedImages {
		policy += "; img-src data:;"
	}
	w.Header().Set("Content-Security-Policy", policy)
	w.WriteHeader(status)
	_, err := fmt.Fprintf(w, `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><title>%s</title><style>%s</style></head><body><main>%s</main></body></html>`, html.EscapeString(title), style, body)
	return nil, true, err
}

var selfHostedMCPTypeLabels = map[string]string{
	"context":                  "Memories, plans, and instructions",
	hostedMCPWriteType:         "Create memories and update plans (requires memories, plans, and instructions and a team project)",
	hostedMCPMemoryUpdatesType: "Update existing memories (requires Create memories and update plans)",
	hostedMCPPrivateWritesType: "Save changes to Only me items (requires Only me items and Create memories and update plans)",
	"sessions":                 "Session conversations",
	"session_tools":            "Session tool calls and results (requires sessions)",
	"skills":                   "Skills and supporting files",
	hostedMCPInboxType:         "Inbox messages",
	hostedMCPInboxManage:       "Send messages and manage handoffs (requires inbox messages)",
	hostedMCPCLILogin:          "Sign in the thencee CLI",
	hostedMCPCLIWrites:         "Save changes from the thencee CLI",
}

func selfHostedMCPOption(name, value, label string, selected bool) string {
	checked := ""
	if selected {
		checked = " checked"
	}
	return fmt.Sprintf(`<label class="opt"><input type="checkbox" name="%s" value="%s"%s><span>%s</span></label>`,
		name, html.EscapeString(value), checked, html.EscapeString(label))
}

func selfHostedMCPSelectedTypes(values []string, writeRequested bool) []string {
	if len(values) > len(hostedMCPDataTypes) {
		return nil
	}
	formTypes := make([]any, 0, len(values))
	for _, value := range values {
		if _, ok := selfHostedMCPTypeLabels[value]; !ok ||
			((value == hostedMCPInboxManage || value == hostedMCPCLIWrites || hostedMCPTextWriteType(value)) && !writeRequested) {
			return nil
		}
		// A hidden dependent checkbox can still be submitted by the script-free form.
		if (value == "session_tools" && !includes(values, "sessions")) ||
			(value == hostedMCPInboxManage && !includes(values, hostedMCPInboxType)) ||
			(value == hostedMCPCLIWrites && !includes(values, hostedMCPCLILogin)) {
			continue
		}
		formTypes = append(formTypes, value)
	}
	return hostedMCPValidDataTypes(formTypes)
}

func selfHostedMCPConsentOptions(projects []any, types []string, personalAvailable, writeRequested bool, form url.Values) (string, string) {
	if len(projects) == 0 && !personalAvailable {
		return `<p class="mcp-scope">No destinations are available. Project owners can enable team access in <a style="color:inherit" href="/hosted-mcp/connections">Hosted MCP connections</a>.</p>`, ""
	}
	tooManyProjects := len(projects) > selfHostedMCPProjectLimit
	initial := form == nil
	destinations := []string{}
	if len(projects) == 1 {
		destinations = append(destinations, "1 eligible team project")
	} else if len(projects) > 1 {
		destinations = append(destinations, fmt.Sprintf("%d eligible team projects", len(projects)))
	}
	if personalAvailable {
		destinations = append(destinations, "your Only me items")
	}
	var summary strings.Builder
	summary.WriteString(`<p class="mcp-scope">Allowing access lets this agent read the data you select`)
	if writeRequested {
		summary.WriteString(`<span class="mcp-inbox-write">, send messages, and manage handoffs</span>`)
	}
	fmt.Fprintf(&summary, " in %s.</p>", strings.Join(destinations, " and "))

	var advanced strings.Builder
	advanced.WriteString(`<div class="mcp-advanced-wrap">
<button type="button" class="mcp-advanced" popovertarget="mcp-permissions" aria-haspopup="dialog">Advanced permissions</button>
<input type="checkbox" class="mcp-fallback-toggle" id="mcp-advanced-fallback" aria-controls="mcp-permissions">
<label class="mcp-fallback-trigger" for="mcp-advanced-fallback">Advanced permissions</label>
<section id="mcp-permissions" class="mcp-permission-panel" popover="auto" role="dialog" aria-labelledby="mcp-permissions-title">
  <header><h2 id="mcp-permissions-title">Advanced permissions</h2><button type="button" class="mcp-close" popovertarget="mcp-permissions" popovertargetaction="hide" aria-label="Close permissions" autofocus>×</button></header>
  <div class="mcp-permission-options"><fieldset><legend>Destinations</legend>`)
	if personalAvailable {
		advanced.WriteString(selfHostedMCPOption("personalCloud", "1", "Only me items", initial || form.Get("personalCloud") == "1"))
	}
	for _, project := range projects {
		id := text(field(project, "id"))
		selected := (initial && !tooManyProjects) || includes(form["projectId"], id)
		advanced.WriteString(selfHostedMCPOption("projectId", id, text(field(project, "name")), selected))
	}
	if personalAvailable && len(projects) > 0 {
		advanced.WriteString(`<p class="mcp-note">Only me items gives the agent your Only me items from all your projects, not only the selected ones. ` +
			`The agent lists them beside the team's items, marked as visible only to you.</p>`)
	}
	advanced.WriteString(`</fieldset><fieldset><legend>Permissions</legend>`)
	for _, kind := range types {
		if (kind == hostedMCPInboxManage || kind == hostedMCPCLIWrites) && !writeRequested {
			continue
		}
		if hostedMCPTextWriteType(kind) && (!writeRequested || len(projects) == 0 || kind == hostedMCPPrivateWritesType && !personalAvailable) {
			continue
		}
		if label, ok := selfHostedMCPTypeLabels[kind]; ok {
			// Saving text and signing in the CLI always need a separate choice.
			selected := (initial && kind != "session_tools" && !hostedMCPCLIType(kind) && !hostedMCPTextWriteType(kind)) || includes(form["dataType"], kind)
			advanced.WriteString(selfHostedMCPOption("dataType", kind, label, selected))
		}
	}
	// Write access also lists sync, which asks the user's apps to act.
	if writeRequested && len(projects) > 0 {
		advanced.WriteString(`<p class="mcp-note">Write permissions also let this agent ask your running Orka apps to sync its team projects.</p>`)
	}
	advanced.WriteString(`</fieldset></div></section></div>`)
	if tooManyProjects {
		fmt.Fprintf(&advanced, `<p class="mcp-note">Choose up to %d team projects in Advanced permissions.</p>`, selfHostedMCPProjectLimit)
	} else if initial && includes(types, hostedMCPCLILogin) {
		advanced.WriteString(`<p class="mcp-note">Eligible access is preselected. To share session tool calls and results, or to sign in the thencee CLI, enable them under Advanced permissions.</p>`)
	} else if initial {
		advanced.WriteString(`<p class="mcp-note">Eligible access is preselected. To share session tool calls and results, enable them under Advanced permissions.</p>`)
	} else {
		advanced.WriteString(`<p class="mcp-note">Review your selection in Advanced permissions before continuing.</p>`)
	}
	return summary.String(), advanced.String()
}

func (a *API) serveSelfHostedMCPConsent(w http.ResponseWriter, r *http.Request, origin, legacy string) (any, bool, error) {
	config := a.Settings.hostedMCP
	if config == nil || a.Settings.dashboardBridgeEnabled() {
		return nil, false, &HTTPError{Status: 404, Message: "Not found"}
	}
	if r.Method != http.MethodGet && r.Method != http.MethodPost {
		return nil, false, &HTTPError{Status: 405, Message: "Method not allowed"}
	}
	if r.Method == http.MethodPost {
		if !hostedMCPForm(w, r) {
			return writeSelfHostedHTML(w, 400, "Invalid request", "<h1>Invalid request</h1><p>Start a new connection from your cloud agent.</p>", "")
		}
	}
	transaction := r.URL.Query().Get("transaction")
	retry := r.URL.Query().Get("retry") == "1"
	if r.Method == http.MethodPost {
		transaction = r.PostForm.Get("transaction")
		retry = r.PostForm.Get("retry") == "1"
	}
	if !validDigest(transaction) {
		return writeSelfHostedHTML(w, 400, "Invalid connection request", "<h1>Connection request unavailable</h1><p>Start a new connection from your cloud agent.</p>", "")
	}

	pendingRaw, err := a.Store.read(r.Context(), func(q *Queries) any {
		return q.One(`select a.transaction_hash,c.name,c.registration_hash,a.redirect_uri,a.state,a.write_requested,coalesce(a.resource_uri,$3) as resource
			from orka.hosted_mcp_authorizations a join orka.hosted_mcp_clients c on c.id=a.client_id
			where a.transaction_hash in ($1,$2) and a.expires_at>now() and a.code_hash is null`,
			hostedMCPCredentialHash(transaction, false), hostedMCPCredentialHash(transaction, true), legacy)
	})
	if err != nil {
		return nil, false, err
	}
	pending := object(pendingRaw)
	if pending == nil || !config.allowsClientRedirect(text(pending["redirect_uri"]), text(pending["registration_hash"])) || !config.resourceAllowed(text(pending["resource"]), legacy) {
		return writeSelfHostedHTML(w, 404, "Request expired", "<h1>Connection request expired</h1><p>Start a new connection from your cloud agent.</p>", "")
	}
	callback, _ := url.Parse(text(pending["redirect_uri"]))
	callbackOrigin, _ := canonicalOrigin(text(pending["redirect_uri"]))
	clientName := text(pending["name"])
	writeRequested := flag(pending["write_requested"])

	var signedUser, signedEmail string
	if cookie, err := r.Cookie(selfHostedConsentCookie); err == nil {
		if payload, ok := a.verifySelfHostedToken("consent:"+transaction, cookie.Value); ok {
			parts := strings.SplitN(payload, "\t", 2)
			if len(parts) == 2 && validUUID(parts[0]) {
				signedUser, signedEmail = parts[0], parts[1]
			}
		}
	}

	notice := ""
	if r.Method == http.MethodPost {
		action := r.PostForm.Get("action")
		switch action {
		case "deny":
			_, err := a.Store.transaction(r.Context(), func(q *Queries) any {
				q.Exec("delete from orka.hosted_mcp_authorizations where transaction_hash=$1", pending["transaction_hash"])
				return nil
			})
			if err != nil {
				return nil, false, err
			}
			setSelfHostedCookie(w, origin, selfHostedConsentCookie, hostedMCPConsentPath, "", -1)
			params := callback.Query()
			params.Set("state", text(pending["state"]))
			params.Set("iss", origin+hostedMCPIssuerPath)
			params.Set("error", "access_denied")
			callback.RawQuery = params.Encode()
			http.Redirect(w, r, callback.String(), http.StatusSeeOther)
			return nil, true, nil
		case "signin":
			email := strings.TrimSpace(r.PostForm.Get("email"))
			password := r.PostForm.Get("password")
			uid, resolvedEmail, signErr := a.selfHostedSignInAccount(r, email, password)
			if signErr != nil {
				notice = signInNotice(signErr)
			} else {
				token := a.signSelfHostedToken("consent:"+transaction, uid+"\t"+resolvedEmail)
				setSelfHostedCookie(w, origin, selfHostedConsentCookie, hostedMCPConsentPath, token, 600)
				query := url.Values{"transaction": {transaction}}
				if retry {
					query.Set("retry", "1")
				}
				http.Redirect(w, r, hostedMCPConsentPath+"?"+query.Encode(), http.StatusSeeOther)
				return nil, true, nil
			}
		case "approve":
			proof := r.PostForm.Get("proof")
			expectedProof := a.signSelfHostedToken("approve:"+transaction, signedUser)
			if signedUser == "" || subtle.ConstantTimeCompare([]byte(proof), []byte(expectedProof)) != 1 {
				notice = "Sign in again to review your access choices."
				signedUser = ""
				retry = true
			} else {
				selectedProjects := unique(r.PostForm["projectId"])
				selectedTypes := selfHostedMCPSelectedTypes(r.PostForm["dataType"], writeRequested)
				if len(a.offeredTypes(selectedTypes)) != len(selectedTypes) {
					selectedTypes = nil
				}
				personal := r.PostForm.Get("personalCloud") == "1"
				if selectedTypes == nil || (!personal && len(selectedProjects) == 0) || len(selectedProjects) > selfHostedMCPProjectLimit {
					notice = "Choose at least one destination and one data type."
					if len(selectedProjects) > selfHostedMCPProjectLimit {
						notice = fmt.Sprintf("Choose up to %d team projects for this connection.", selfHostedMCPProjectLimit)
					} else if values := r.PostForm["dataType"]; config.cliLogin && includes(values, hostedMCPCLILogin) && !hostedMCPCLIReadable(values) {
						notice = hostedMCPCLINeedsReadable
					}
				} else if includes(selectedTypes, hostedMCPWriteType) && (!a.hostedMCPSelfHostedTextWrites() || len(selectedProjects) == 0) {
					notice = "Choose at least one team project to allow updates."
				} else if includes(selectedTypes, hostedMCPPrivateWritesType) && !personal {
					notice = "Choose Only me items to allow Only me saves."
				} else {
					redirectResult, txErr := a.Store.transaction(r.Context(), func(q *Queries) any {
						row := q.One(`select a.transaction_hash,a.redirect_uri,a.state,a.write_requested,coalesce(a.resource_uri,$3) as resource,c.registration_hash
							from orka.hosted_mcp_authorizations a join orka.hosted_mcp_clients c on c.id=a.client_id
							where a.transaction_hash in ($1,$2) and a.expires_at>now() and a.code_hash is null for update of a`,
							hostedMCPCredentialHash(transaction, false), hostedMCPCredentialHash(transaction, true), legacy)
						if !q.Require(row != nil && config.allowsClientRedirect(text(row["redirect_uri"]), text(row["registration_hash"])), 404, "Connection request expired") {
							return nil
						}
						if (includes(selectedTypes, hostedMCPInboxManage) || includes(selectedTypes, hostedMCPCLIWrites) || includes(selectedTypes, hostedMCPWriteType)) &&
							!q.Require(flag(row["write_requested"]), 400, "The client did not request write access") {
							return nil
						}
						if personal && !q.Require(privateCloudMCPRead(q, signedUser), 409, "MCP access to your Only me items is paused") {
							return nil
						}
						normalized := make([]string, len(selectedProjects))
						for i, p := range selectedProjects {
							normalized[i] = strings.ToLower(strings.TrimSpace(p))
						}
						if !q.Require(a.hostedMCPGrantable(q, signedUser, normalized), 403, "Project is unavailable for hosted MCP") {
							return nil
						}
						code := hex.EncodeToString(randomBytes(32))
						resource := text(row["resource"])
						if includes(selectedTypes, hostedMCPWriteType) {
							selectedTypes = append(selectedTypes, hostedMCPSelfHostedTextConsent)
						}
						q.Exec(`update orka.hosted_mcp_authorizations set code_hash=$2,user_id=$3,project_ids=$4::text[]::uuid[],data_types=$5,
							personal_cloud=$6,consented_at=transaction_timestamp(),expires_at=now()+interval '2 minutes' where transaction_hash=$1`,
							row["transaction_hash"], hostedMCPCredentialHash(code, resource != legacy), signedUser, normalized, selectedTypes, personal)
						cb, _ := url.Parse(text(row["redirect_uri"]))
						params := cb.Query()
						params.Set("state", text(row["state"]))
						params.Set("iss", origin+hostedMCPIssuerPath)
						params.Set("code", code)
						cb.RawQuery = params.Encode()
						return cb.String()
					})
					if txErr != nil {
						notice = "Could not approve this connection. Review your choices and try again."
					} else {
						setSelfHostedCookie(w, origin, selfHostedConsentCookie, hostedMCPConsentPath, "", -1)
						http.Redirect(w, r, text(redirectResult), http.StatusSeeOther)
						return nil, true, nil
					}
				}
			}
		}
	}

	errHTML := ""
	if notice != "" {
		errHTML = fmt.Sprintf(`<div class="err" role="alert">%s</div>`, html.EscapeString(notice))
	}
	if signedUser == "" {
		retryField := ""
		if retry {
			retryField = `<input type="hidden" name="retry" value="1">`
		}
		body := fmt.Sprintf(`<h1>Authorize %s</h1><p>Returns to <strong>%s</strong>. Sign in with your Orka server account to review the access this agent is requesting.</p>%s<form method="post" action="%s"><input type="hidden" name="transaction" value="%s">%s<label for="email">Email</label><input id="email" name="email" type="email" required autocomplete="username"><label for="password">Password</label><input id="password" name="password" type="password" required autocomplete="current-password"><div class="row"><button type="submit" name="action" value="deny" formnovalidate>Deny</button><button type="submit" name="action" value="signin" class="primary">Continue</button></div></form>`,
			html.EscapeString(clientName), html.EscapeString(callback.Host), errHTML, hostedMCPConsentPath, html.EscapeString(transaction), retryField)
		return writeSelfHostedHTML(w, 200, "Authorize cloud agent", body, callbackOrigin)
	}

	projectsRaw, err := a.Store.read(r.Context(), func(q *Queries) any {
		return Object{
			"projects": a.hostedMCPProjects(q, signedUser, config.projectIDs),
			"personal": privateCloudMCPRead(q, signedUser),
		}
	})
	if err != nil {
		return nil, false, err
	}
	projData := object(projectsRaw)
	selection := r.PostForm
	if retry && selection == nil {
		// A sign-in retry cannot recover the previous selection. Ask for it again.
		selection = url.Values{}
	}
	types := a.offeredTypes(hostedMCPDataTypes)
	if !a.hostedMCPSelfHostedTextWrites() {
		types = slices.DeleteFunc(slices.Clone(types), hostedMCPTextWriteType)
	}
	scope, advanced := selfHostedMCPConsentOptions(array(projData["projects"]), types, flag(projData["personal"]), writeRequested, selection)
	view := selfHostedConsentView{
		clientName:     clientName,
		clientIcon:     config.selfHostedConsentClientIcon(text(pending["redirect_uri"])),
		callbackHost:   callback.Host,
		callbackOrigin: callbackOrigin,
		account:        signedEmail,
		notice:         notice,
		transaction:    transaction,
		proof:          a.signSelfHostedToken("approve:"+transaction, signedUser),
		scope:          scope,
		advanced:       advanced,
	}
	return view.write(w)
}

// selfHostedSignIn is how the connections page shows a thencee sign-in.
type selfHostedSignIn struct{ name, signedIn, signOut string }

// selfHostedSignIns names the listed thencee sign-ins as Dashboard does. A
// sign-in is named by its label, or else by its platform, so many share a
// name. Each Sign out adds the connection's client and the minute signed in,
// and sign-ins whose names still match are numbered from the oldest, so a
// newer one doesn't change the others' numbers. A label can look like a
// numbered name, so numbering skips any name already in use.
func selfHostedSignIns(rows []Object, logins map[string][]Object) map[string]selfHostedSignIn {
	type listed struct {
		id, name, client, signedIn string
		at                         time.Time
		index                      int
	}
	signOut := func(login listed, name string) string {
		return "Sign out " + name + " for " + login.client + ", signed in " + login.signedIn
	}
	all := []listed{}
	for _, row := range rows {
		for _, login := range logins[text(row["id"])] {
			name := text(login["label"])
			if platform, known := cliDevicePlatforms[text(login["platform"])]; name == "" && known {
				name = "thencee on " + platform
			} else if name == "" {
				name = "thencee"
			}
			at, _ := time.Parse(time.RFC3339, text(login["createdAt"]))
			all = append(all, listed{text(login["id"]), name, text(row["clientName"]), at.UTC().Format("Jan 2, 2006, 3:04 PM") + " UTC", at, len(all)})
		}
	}
	// The list is newest first, so of two made at the same time, the later one
	// listed is older.
	slices.SortFunc(all, func(a, b listed) int {
		if order := a.at.Compare(b.at); order != 0 {
			return order
		}
		return b.index - a.index
	})
	total, used, counted := map[string]int{}, map[string]bool{}, map[string]int{}
	for _, login := range all {
		total[signOut(login, login.name)]++
	}
	for same, count := range total {
		used[same] = count == 1
	}
	names := map[string]selfHostedSignIn{}
	for _, login := range all {
		name, same := login.name, signOut(login, login.name)
		if total[same] != 1 {
			number := counted[same] + 1
			for used[signOut(login, fmt.Sprintf("%s (%d)", login.name, number))] {
				number++
			}
			counted[same] = number
			name = fmt.Sprintf("%s (%d)", login.name, number)
			used[signOut(login, name)] = true
		}
		names[login.id] = selfHostedSignIn{name, login.signedIn, signOut(login, name)}
	}
	return names
}

// selfHostedConnectionNames names each listed connection by its client and the
// day it was made. An expired connection stays listed while its sign-ins last,
// so a client reconnected since is listed twice. A client's connections made
// the same day are numbered from the oldest, as sign-ins are. Each name ends in
// its year, so a numbered name can't match another name.
func selfHostedConnectionNames(rows []Object) map[string]string {
	names, total, counted := map[string]string{}, map[string]int{}, map[string]int{}
	for _, row := range rows {
		created, _ := time.Parse(time.RFC3339, text(row["createdAt"]))
		name := text(row["clientName"]) + ", connected " + created.UTC().Format("Jan 2, 2006")
		names[text(row["id"])] = name
		total[name]++
	}
	// The list is newest first.
	for _, row := range slices.Backward(rows) {
		if id := text(row["id"]); total[names[id]] > 1 {
			counted[names[id]]++
			names[id] = fmt.Sprintf("%s (%d)", names[id], counted[names[id]])
		}
	}
	return names
}

func (a *API) serveSelfHostedMCPConnections(w http.ResponseWriter, r *http.Request, origin, legacy string) (any, bool, error) {
	config := a.Settings.hostedMCP
	if config == nil || a.Settings.dashboardBridgeEnabled() {
		return nil, false, &HTTPError{Status: 404, Message: "Not found"}
	}
	if r.Method != http.MethodGet && r.Method != http.MethodPost {
		return nil, false, &HTTPError{Status: 405, Message: "Method not allowed"}
	}
	var signedUser, signedEmail string
	if cookie, err := r.Cookie(selfHostedManageCookie); err == nil {
		if payload, ok := a.verifySelfHostedToken("manage", cookie.Value); ok {
			parts := strings.SplitN(payload, "\t", 2)
			if len(parts) == 2 && validUUID(parts[0]) {
				signedUser, signedEmail = parts[0], parts[1]
			}
		}
	}
	notice := ""
	if r.Method == http.MethodPost {
		if !hostedMCPForm(w, r) {
			return writeSelfHostedHTML(w, 400, "Invalid request", "<h1>Invalid request</h1>", "")
		}
		action := r.PostForm.Get("action")
		switch action {
		case "signin":
			uid, resolvedEmail, signErr := a.selfHostedSignInAccount(r, strings.TrimSpace(r.PostForm.Get("email")), r.PostForm.Get("password"))
			if signErr != nil {
				notice = signInNotice(signErr)
			} else {
				token := a.signSelfHostedToken("manage", uid+"\t"+resolvedEmail)
				setSelfHostedCookie(w, origin, selfHostedManageCookie, hostedMCPManagePath, token, 1800)
				http.Redirect(w, r, hostedMCPManagePath, http.StatusSeeOther)
				return nil, true, nil
			}
		case "signout":
			setSelfHostedCookie(w, origin, selfHostedManageCookie, hostedMCPManagePath, "", -1)
			http.Redirect(w, r, hostedMCPManagePath, http.StatusSeeOther)
			return nil, true, nil
		case "enable_project", "disable_project":
			project := r.PostForm.Get("project")
			proof := r.PostForm.Get("projectProof")
			expected := a.signSelfHostedToken(action+":"+project, signedUser)
			if signedUser != "" && validUUID(project) && subtle.ConstantTimeCompare([]byte(proof), []byte(expected)) == 1 {
				_, err := a.setHostedMCPProjectAccess(r, signedUser, project, action == "enable_project")
				if err == nil {
					http.Redirect(w, r, hostedMCPManagePath, http.StatusSeeOther)
					return nil, true, nil
				}
			}
			notice = "Could not update team access."
		case "revoke":
			id := r.PostForm.Get("id")
			proof := r.PostForm.Get("proof")
			expected := a.signSelfHostedToken("revoke:"+id, signedUser)
			if signedUser != "" && validUUID(id) && subtle.ConstantTimeCompare([]byte(proof), []byte(expected)) == 1 {
				_, err := a.Store.transaction(r.Context(), func(q *Queries) any {
					changed := q.Exec("update orka.hosted_mcp_connections set revoked_at=coalesce(revoked_at,now()) where id=$1 and user_id=$2", id, signedUser)
					q.Require(changed == 1, 404, "Connection unavailable")
					return nil
				})
				if err == nil {
					http.Redirect(w, r, hostedMCPManagePath, http.StatusSeeOther)
					return nil, true, nil
				}
			}
			notice = "Could not revoke connection."
		case "revoke_cli_login":
			id := r.PostForm.Get("id")
			expected := a.signSelfHostedToken("revoke-cli:"+id, signedUser)
			if signedUser != "" && validUUID(id) && subtle.ConstantTimeCompare([]byte(r.PostForm.Get("proof")), []byte(expected)) == 1 {
				_, err := a.Store.transaction(r.Context(), func(q *Queries) any { return revokeCLILogin(q, signedUser, id) })
				if err == nil {
					http.Redirect(w, r, hostedMCPManagePath, http.StatusSeeOther)
					return nil, true, nil
				}
			}
			notice = "Could not sign out thencee."
		case "update_projects":
			id := r.PostForm.Get("id")
			expected := a.signSelfHostedToken("projects:"+id, signedUser)
			notice = "Could not update the connection's projects."
			if signedUser != "" && validUUID(id) && subtle.ConstantTimeCompare([]byte(r.PostForm.Get("proof")), []byte(expected)) == 1 {
				_, err := a.Store.transaction(r.Context(), func(q *Queries) any {
					return a.updateHostedMCPConnectionProjects(q, signedUser, id, r.PostForm["projectId"], nil)
				})
				if err == nil {
					http.Redirect(w, r, hostedMCPManagePath, http.StatusSeeOther)
					return nil, true, nil
				}
				// A refusal says what to choose instead.
				var refused *HTTPError
				if errors.As(err, &refused) {
					notice = strings.TrimSuffix(refused.Message, ".") + "."
				}
			}
		}
	}
	errHTML := ""
	if notice != "" {
		errHTML = fmt.Sprintf(`<div class="err" role="alert">%s</div>`, html.EscapeString(notice))
	}
	if signedUser == "" {
		body := fmt.Sprintf(`<h1>Hosted MCP connections</h1><p>Sign in with your Orka server account to review or revoke active agent connections.</p>%s<form method="post" action="%s"><label for="email">Email</label><input id="email" name="email" type="email" required autocomplete="username"><label for="password">Password</label><input id="password" name="password" type="password" required autocomplete="current-password"><div class="row"><button type="submit" name="action" value="signin" class="primary">Sign in</button></div></form>`, errHTML, hostedMCPManagePath)
		return writeSelfHostedHTML(w, 200, "Hosted MCP connections", body, "")
	}
	settings, err := a.Store.read(r.Context(), func(q *Queries) any {
		rows := q.Rows(`select c.id,d.name as "clientName",d.registration_hash,c.redirect_uri,c.data_types as "dataTypes",c.personal_cloud as "personalCloud",`+hostedMCPActiveProjectIDs+` as "projectIds",
			c.expires_at<=now() as "mcpExpired",c.created_at as "createdAt"
			from orka.hosted_mcp_connections c join orka.hosted_mcp_clients d on d.id=c.client_id
			where c.user_id=$1 and `+hostedMCPListedConnection+` order by c.created_at desc limit 100`, signedUser, config.projectIDs)
		return Object{"connections": rows, "ownedProjects": hostedMCPOwnedProjects(q, signedUser, config.projectIDs),
			"privateCloudAvailable": privateCloudMCPRead(q, signedUser), "cliLogins": cliLoginsByConnection(q, signedUser),
			"projects": a.hostedMCPProjects(q, signedUser, config.projectIDs)}
	})
	if err != nil {
		return nil, false, err
	}
	var listHTML strings.Builder
	data := object(settings)
	rows := data["connections"].([]Object)
	logins := data["cliLogins"].(map[string][]Object)
	choosable := data["projects"].([]Object)
	listedLogins := false
	if len(rows) == 0 {
		listHTML.WriteString(`<p>No active Hosted MCP connections.</p>`)
	} else {
		listHTML.WriteString(`<ul>`)
		signIns, connections := selfHostedSignIns(rows, logins), selfHostedConnectionNames(rows)
		for _, row := range rows {
			id := text(row["id"])
			cb, _ := url.Parse(text(row["redirect_uri"]))
			proof := a.signSelfHostedToken("revoke:"+id, signedUser)
			destinations := []string{}
			if n := len(stringsOf(row["projectIds"])); n > 0 {
				destinations = append(destinations, fmt.Sprintf("Team projects (%d)", n))
			}
			if flag(row["personalCloud"]) && flag(data["privateCloudAvailable"]) {
				destinations = append(destinations, "Only me items")
			}
			allowed := config.allowsClientRedirect(text(row["redirect_uri"]), text(row["registration_hash"]))
			if !allowed {
				destinations = []string{"Client callback no longer allowed"}
			} else if len(destinations) == 0 {
				destinations = append(destinations, "No active destinations")
			}
			chooseHTML := ""
			if allowed && !flag(row["mcpExpired"]) && len(choosable) > 0 {
				chooseHTML = a.selfHostedConnectionProjects(signedUser, connections[id], row, choosable)
			}
			types := a.offeredTypes(stringsOf(row["dataTypes"]))
			for i, kind := range types {
				if label, ok := selfHostedMCPTypeLabels[kind]; ok {
					types[i] = label
				}
			}
			cliHTML := ""
			for _, login := range logins[id] {
				loginID := text(login["id"])
				signIn := signIns[loginID]
				until, _ := time.Parse(time.RFC3339, text(login["expiresAt"]))
				cliHTML += fmt.Sprintf(`<li>%s, signed in %s, until %s<form method="post" action="%s"><input type="hidden" name="id" value="%s"><input type="hidden" name="proof" value="%s"><button type="submit" name="action" value="revoke_cli_login" aria-label="%s">Sign out</button></form></li>`,
					html.EscapeString(signIn.name), html.EscapeString(signIn.signedIn), until.UTC().Format("Jan 2, 2006"), hostedMCPManagePath, html.EscapeString(loginID),
					html.EscapeString(a.signSelfHostedToken("revoke-cli:"+loginID, signedUser)), html.EscapeString(signIn.signOut))
			}
			connection := connections[id]
			if cliHTML != "" {
				listedLogins = true
				cliHTML = "<p>thencee CLI sign-ins for " + html.EscapeString(connection) + ":</p><ul>" + cliHTML + "</ul>"
			}
			if flag(row["mcpExpired"]) {
				cliHTML = "<p>MCP access expired. Its thencee sign-ins last until they end or you revoke the connection.</p>" + cliHTML
			}
			listHTML.WriteString(fmt.Sprintf(`<li><strong>%s</strong> (%s)<p>Destinations: %s</p><p>Data: %s</p>%s%s<form method="post" action="%s"><input type="hidden" name="id" value="%s"><input type="hidden" name="proof" value="%s"><button type="submit" name="action" value="revoke" aria-label="Revoke %s">Revoke</button></form></li>`,
				html.EscapeString(text(row["clientName"])), html.EscapeString(cb.Host), html.EscapeString(strings.Join(destinations, ", ")), html.EscapeString(strings.Join(types, ", ")), chooseHTML, cliHTML, hostedMCPManagePath, html.EscapeString(id), html.EscapeString(proof), html.EscapeString(connection)))
		}
		listHTML.WriteString(`</ul>`)
	}
	// Sign-ins stay listed while sign-in is off, so they can be signed out.
	offHTML := ""
	if listedLogins && !config.cliLogin {
		offHTML = `<p>thencee sign-in is turned off on this server. Existing sign-ins can't be used, but you can still sign them out.</p>`
	}
	var teamHTML strings.Builder
	projects := data["ownedProjects"].([]Object)
	if len(projects) > 0 {
		teamHTML.WriteString(`<h2>Team access</h2><p>Enable projects before members can select them during consent. Re-enabling a project requires fresh consent.</p><ul>`)
		for _, project := range projects {
			action, label := "enable_project", "Enable team access"
			if flag(project["enabled"]) {
				action, label = "disable_project", "Disable team access"
			}
			id, name := text(project["id"]), text(project["name"])
			proof := a.signSelfHostedToken(action+":"+id, signedUser)
			teamHTML.WriteString(fmt.Sprintf(`<li><strong>%s</strong><form method="post" action="%s"><input type="hidden" name="project" value="%s"><input type="hidden" name="projectProof" value="%s"><button type="submit" name="action" value="%s" aria-label="%s for %s">%s</button></form></li>`,
				html.EscapeString(name), hostedMCPManagePath, html.EscapeString(id), html.EscapeString(proof), action, label, html.EscapeString(name), label))
		}
		teamHTML.WriteString(`</ul>`)
	}
	body := fmt.Sprintf(`<h1>Hosted MCP connections</h1><p>Signed in as <strong>%s</strong>. Server URL: <code>%s</code></p>%s<h2>Active connections</h2>%s%s%s<form method="post" action="%s"><button type="submit" name="action" value="signout">Sign out</button></form>`,
		html.EscapeString(signedEmail), html.EscapeString(config.serverURL(legacy)), errHTML, offHTML, listHTML.String(), teamHTML.String(), hostedMCPManagePath)
	return writeSelfHostedHTML(w, 200, "Hosted MCP connections", body, "")
}

// selfHostedConnectionProjects lets a connection's owner choose its team
// projects again, for example after joining one, from the projects consent
// would offer. Its current ones start checked. Saving is fresh consent to
// each chosen project. The control is named for the connection, as its Revoke
// button is, so a screen reader can tell the connections apart.
func (a *API) selfHostedConnectionProjects(user, name string, connection Object, choosable []Object) string {
	id, current := text(connection["id"]), stringsOf(connection["projectIds"])
	var options strings.Builder
	for _, project := range choosable {
		projectID := text(project["id"])
		options.WriteString(selfHostedMCPOption("projectId", projectID, text(project["name"]), includes(current, projectID)))
	}
	return fmt.Sprintf(`<details><summary aria-label="Choose projects for %s">Choose projects</summary><form method="post" action="%s"><input type="hidden" name="id" value="%s"><input type="hidden" name="proof" value="%s"><fieldset><legend>Team projects</legend>%s</fieldset><p>The connection gets the data access above in each project you choose, and saving counts as fresh consent to them.</p><div class="row"><button type="submit" name="action" value="update_projects" class="primary">Save projects</button></div></form></details>`,
		html.EscapeString(name), hostedMCPManagePath, html.EscapeString(id), html.EscapeString(a.signSelfHostedToken("projects:"+id, user)), options.String())
}
