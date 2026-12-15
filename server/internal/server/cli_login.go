package server

import (
	"context"
	"encoding/base64"
	"fmt"
	"log"
	"net/http"
	"regexp"
	"slices"
	"strings"
	"time"
	"unicode/utf8"
)

// A Hosted MCP connection can sign in the thencee CLI. Its assistant creates a
// single-use ticket, and the CLI exchanges the ticket for its own credential.
// User-facing text names the CLI thencee; the API calls it the CLI.
const (
	hostedMCPCLILogin     = "cli_login"
	hostedMCPCLIWrites    = "cli_writes"
	hostedMCPCLILoginTool = "create_cli_login"
	cliTicketPrefix       = "thencee_ticket_"
	cliCredentialPrefix   = "thencee_cli_"
	cliLoginPath          = "/v2/cli/login"
	cliCredentialPath     = "/v2/cli/credential"
	cliHandoffPath        = "/v2/cli/handoff"
	cliSessionCopyType    = "application/vnd.thencee.session-copy+json"
	cliSessionCopyLimit   = 64 * 1024 * 1024
	cliLabelLimit         = 64
	cliUnusedTicketLimit  = 5
	cliHourlyTicketLimit  = 30
	cliConnectionLimit    = 10
	cliAccountLimit       = 100
)

var (
	cliTicketPattern     = regexp.MustCompile(`^thencee_ticket_[A-Za-z0-9_-]{43}$`)
	cliCredentialPattern = regexp.MustCompile(`^thencee_cli_[A-Za-z0-9_-]{43}$`)
)

func hostedMCPCLIType(kind string) bool {
	return kind == hostedMCPCLILogin || kind == hostedMCPCLIWrites
}

func configureCLILogin(settings *AuthSettings, value string) error {
	switch value {
	case "", "false":
		return nil
	case "true":
		if settings.hostedMCP == nil {
			return fmt.Errorf("ORKA_HOSTED_MCP_CLI_LOGIN requires Hosted MCP to be enabled")
		}
		settings.hostedMCP.cliLogin = true
		return nil
	}
	return fmt.Errorf("ORKA_HOSTED_MCP_CLI_LOGIN must be true or false")
}

func (a *API) cliLoginEnabled() bool {
	return a.Settings.hostedMCP != nil && a.Settings.hostedMCP.cliLogin
}

// offeredTypes leaves out the CLI data types while CLI sign-in is turned off.
// Existing grants keep them, and they apply again when it is turned back on.
func (a *API) offeredTypes(types []string) []string {
	if a.cliLoginEnabled() {
		return types
	}
	return slices.DeleteFunc(slices.Clone(types), hostedMCPCLIType)
}

var hostedMCPCLILoginToolDefinition = func() Object {
	tool := hostedMCPTool(hostedMCPCLILoginTool, "Create a single-use ticket that signs in the thencee CLI with this connection's access. Show the returned command to the user, who runs it in the terminal where thencee should work. The ticket works once and expires in 10 minutes. Don't save or repeat it.", Object{
		"readOnly": Object{"type": "boolean", "description": "Sign thencee in without permission to save changes. Defaults to the connection's own write access."},
		"label":    Object{"type": "string", "minLength": 1, "maxLength": cliLabelLimit, "description": "Optional name for this sign-in, shown with the connection."},
	})
	annotations := object(tool["annotations"])
	annotations["readOnlyHint"], annotations["idempotentHint"] = false, false
	return tool
}()

// cliLabel accepts an omitted label or a short single line of text.
func cliLabel(raw any) (any, bool) {
	if raw == nil {
		return nil, true
	}
	label, ok := raw.(string)
	label = trim(label)
	if !ok || label == "" || utf8.RuneCountInString(label) > cliLabelLimit || controlCharacter(label) {
		return nil, false
	}
	return label, true
}

func cliTicketHash(ticket string) string { return tokenHash("orka-cli-ticket:" + ticket) }

func cliCredentialHash(credential string) string { return tokenHash("orka-cli:" + credential) }

func cliInvalidTicket() error {
	return &HTTPError{Status: 400, Code: "invalid_ticket", Message: "That thencee ticket is used, expired or unknown. Ask your assistant for a new one."}
}

// cliReplayedTicket tells the person that a used ticket just signed out the
// sign-in it created, for example when a login command runs again from history.
func cliReplayedTicket() error {
	return &HTTPError{Status: 400, Code: "invalid_ticket", Message: "This ticket was already used, so the sign-in it created has been signed out. Ask your assistant for a new ticket."}
}

func cliInvalidCredential() error {
	return &HTTPError{Status: 401, Code: "cli_credential_invalid", Message: "This thencee sign-in expired or was revoked. Sign in again with a new ticket."}
}

func cliLoginUnavailable() error {
	return &HTTPError{Status: 403, Code: "cli_login_unavailable", Message: "This server has turned off thencee sign-in."}
}

func (a *API) createCLILogin(ctx context.Context, grant hostedMCPGrant, input Object) (any, error) {
	invalid := bad("Invalid tool arguments. Check the tool schema.")
	write := grant.write && includes(grant.types, hostedMCPCLIWrites)
	for key, value := range input {
		switch key {
		case "readOnly":
			readOnly, ok := value.(bool)
			if !ok {
				return nil, invalid
			}
			if !readOnly && !write {
				return nil, bad("This connection can sign thencee in read-only. To save changes from thencee, reconnect and allow Save changes from the thencee CLI.")
			}
			write = write && !readOnly
		case "label":
		default:
			return nil, invalid
		}
	}
	label, valid := cliLabel(input["label"])
	if !valid {
		return nil, invalid
	}
	server, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, err
	}
	ticket := cliTicketPrefix + base64.RawURLEncoding.EncodeToString(randomBytes(32))
	issued, err := a.Store.transaction(ctx, func(q *Queries) any {
		// Serialize ticket limits for this account across API processes.
		q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "cli-tickets:"+grant.user)
		quota := q.One(`select count(*) filter (where connection_id=$2 and consumed_at is null and expires_at>now()) as unused,
			count(*) as recent from orka.cli_tickets where user_id=$1 and created_at>now()-interval '1 hour'`, grant.user, grant.connectionID)
		if !q.Require(number(quota["unused"]) < cliUnusedTicketLimit, 429, "This connection has 5 unused thencee tickets. Use one or wait for them to expire.") ||
			!q.Require(number(quota["recent"]) < cliHourlyTicketLimit, 429, "You reached the hourly limit for thencee tickets. Try again later.") {
			return nil
		}
		return q.One(`insert into orka.cli_tickets(ticket_hash,connection_id,user_id,write,label,expires_at)
			values($1,$2,$3,$4,$5,now()+interval '10 minutes') returning expires_at,now()+interval '30 days' as credential_expires_at`,
			cliTicketHash(ticket), grant.connectionID, grant.user, write, label)
	})
	if err != nil {
		return nil, err
	}
	row := object(issued)
	access := cliGrant{hostedMCPGrant: grant}
	access.write = write
	return Object{
		"command": thenceeCommand(a.Settings.hostedMCP.thenceePackage) + " login --server " + server + " --ticket " + ticket, "ticket": ticket, "server": server,
		"expiresAt": row["expires_at"], "credentialExpiresAt": row["credential_expires_at"], "access": access.view(),
	}, nil
}

// cliLoginInstructions is the tool's text for the assistant to relay.
func cliLoginInstructions(answer Object) string {
	expires, _ := time.Parse(time.RFC3339, text(answer["expiresAt"]))
	until, _ := time.Parse(time.RFC3339, text(answer["credentialExpiresAt"]))
	access := object(answer["access"])
	parts := []string{}
	switch projects := len(array(access["projectIds"])); projects {
	case 0:
	case 1:
		parts = append(parts, "1 project")
	default:
		parts = append(parts, fmt.Sprintf("%d projects", projects))
	}
	if flag(access["personal"]) {
		parts = append(parts, "Only me items")
	}
	if len(parts) == 0 {
		parts = append(parts, "no projects yet")
	}
	if flag(access["write"]) {
		parts = append(parts, "can save changes")
	} else {
		parts = append(parts, "read-only")
	}
	return fmt.Sprintf("Run this in the terminal where thencee should work: `%s`. The ticket works once and expires at %s UTC. "+
		"thencee gets this connection's access (%s) until %s. Its credential is stored on this machine, in the system keychain where available. Don't save or repeat the ticket.",
		text(answer["command"]), expires.UTC().Format("15:04"), strings.Join(parts, ", "), until.UTC().Format("2 Jan 2006"))
}

// cliLogin exchanges a ticket for a credential. It needs no sign-in: the
// ticket is the proof, so every unusable ticket gets the same answer.
func (a *API) cliLogin(w http.ResponseWriter, r *http.Request) (any, error) {
	if !a.cliLoginEnabled() || r.Method != http.MethodPost {
		return nil, &HTTPError{Status: 404, Message: "Not found"}
	}
	invalid := &HTTPError{Status: 400, Code: "invalid_request", Message: "Invalid request"}
	if r.Header.Get("Authorization") != "" {
		return nil, invalid
	}
	raw, err := readBytes(w, r, 4096)
	if err != nil {
		return nil, err
	}
	value, err := decode(raw)
	if err == nil {
		value, err = ValidateContract("cliLoginRequest", value)
	}
	input := object(value)
	label, valid := cliLabel(input["label"])
	platform := input["platform"]
	if err != nil || input == nil || !valid || controlCharacter(text(platform)) || controlCharacter(text(input["clientVersion"])) {
		return nil, invalid
	}
	ticketHash := cliTicketHash(text(input["ticket"]))
	config := a.Settings.hostedMCP
	credential := cliCredentialPrefix + base64.RawURLEncoding.EncodeToString(randomBytes(32))
	var replayed any
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		ticket := q.One(`select t.connection_id,t.user_id,t.write,t.label,t.consumed_at,t.credential_id,t.expires_at>now() as live,
			c.revoked_at is null as connected,c.redirect_uri,d.registration_hash
			from orka.cli_tickets t join orka.hosted_mcp_connections c on c.id=t.connection_id join orka.hosted_mcp_clients d on d.id=c.client_id
			where t.ticket_hash=$1 for update of t`, ticketHash)
		if ticket == nil {
			q.Check(cliInvalidTicket())
			return nil
		}
		if ticket["consumed_at"] != nil {
			// A replayed ticket may have leaked with its credential. Revoke it, like a replayed refresh token.
			replayed = q.One(`update orka.cli_credentials set revoked_at=now(),revoked_reason='ticket_replay'
				where id=$1 and revoked_at is null returning id`, ticket["credential_id"])["id"]
			return nil
		}
		if !flag(ticket["live"]) || !flag(ticket["connected"]) || !config.allowsClientRedirect(text(ticket["redirect_uri"]), text(ticket["registration_hash"])) {
			q.Check(cliInvalidTicket())
			return nil
		}
		user, connection := text(ticket["user_id"]), text(ticket["connection_id"])
		q.Exec("select pg_advisory_xact_lock(hashtextextended($1,0))", "cli-credentials:"+user)
		// A revoked connection's sign-ins stop working at once, so they don't count.
		quota := q.One(`select count(*) filter (where k.connection_id=$2) as connection, count(*) as account
			from orka.cli_credentials k join orka.hosted_mcp_connections c on c.id=k.connection_id
			where k.user_id=$1 and k.revoked_at is null and k.expires_at>now() and c.revoked_at is null`, user, connection)
		// The ticket stays unused, so the same command works once a sign-in is signed out.
		if !q.RequireCode(number(quota["connection"]) < cliConnectionLimit, 429, "sign_in_limit",
			"This connection has 10 thencee sign-ins. Sign one out, then run the same command again before the ticket expires.") ||
			!q.RequireCode(number(quota["account"]) < cliAccountLimit, 429, "sign_in_limit",
				"You have 100 thencee sign-ins. Sign one out, then run the same command again before the ticket expires.") {
			return nil
		}
		if label == nil {
			label = ticket["label"]
		}
		id := newID()
		row := q.One(`insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,label,platform,expires_at)
			values($1,$2,$3,$4,$5,$6,$7,now()+interval '30 days') returning id,expires_at`,
			id, connection, user, cliCredentialHash(credential), ticket["write"], label, platform)
		q.Exec("update orka.cli_tickets set consumed_at=now(),credential_id=$2 where ticket_hash=$1", ticketHash, id)
		return row
	})
	if replayed != nil {
		log.Printf("cli_ticket_replayed credential=%s", text(replayed))
	}
	if err != nil {
		return nil, err
	}
	if result == nil && replayed != nil {
		return nil, cliReplayedTicket()
	}
	if result == nil {
		return nil, cliInvalidTicket()
	}
	row := object(result)
	// The exchange isn't a use, so the new sign-in is listed as never used.
	grant, err := a.cliAuthenticate(r.Context(), credential, false)
	if err != nil {
		return nil, err
	}
	server, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, err
	}
	log.Printf("cli_login credential=%s connection=%s", text(row["id"]), grant.connectionID)
	w.WriteHeader(http.StatusCreated)
	return Object{"credential": credential, "credentialId": row["id"], "expiresAt": row["expires_at"], "accountId": grant.user,
		"server": server, "grant": grant.view()}, nil
}

const cliGrantSelect = `select k.id,k.write,k.expires_at,c.id as connection_id,c.user_id,c.data_types,c.personal_cloud,c.write_granted,
	c.redirect_uri,d.registration_hash,d.name as client_name,` + hostedMCPActiveProjectIDs + ` as project_ids
	from orka.cli_credentials k join orka.hosted_mcp_connections c on c.id=k.connection_id join orka.hosted_mcp_clients d on d.id=c.client_id`

// cliAuthenticate loads a credential's live grant, and records the use when it
// serves a request. The issuing connection must still be connected, but its own
// 30 days of MCP access may have run out.
func (a *API) cliAuthenticate(ctx context.Context, credential string, request bool) (*cliGrant, error) {
	if !cliCredentialPattern.MatchString(credential) {
		return nil, cliInvalidCredential()
	}
	if !a.cliLoginEnabled() {
		return nil, a.cliLoginOff(ctx, credential)
	}
	config := a.Settings.hostedMCP
	result, err := a.Store.transaction(ctx, func(q *Queries) any {
		row := q.One(cliGrantSelect+`
			where k.token_hash=$1 and k.revoked_at is null and k.expires_at>now() and c.revoked_at is null`,
			cliCredentialHash(credential), config.projectIDs)
		if row == nil || !config.allowsClientRedirect(text(row["redirect_uri"]), text(row["registration_hash"])) {
			return nil
		}
		if request {
			q.Exec(`update orka.cli_credentials set last_used_at=now() where id=$1 and
				(last_used_at is null or last_used_at<now()-interval '1 minute')`, row["id"])
		}
		if flag(row["personal_cloud"]) && !privateCloudMCPRead(q, text(row["user_id"])) {
			row["personal_cloud"] = false
		}
		return row
	})
	if err != nil {
		return nil, err
	}
	if grant := a.cliGrantForRow(object(result)); grant != nil {
		return grant, nil
	}
	return nil, cliInvalidCredential()
}

func (a *API) cliGrantForRow(row Object) *cliGrant {
	config := a.Settings.hostedMCP
	types := a.offeredTypes(stringsOf(row["data_types"]))
	if row == nil || !includes(types, hostedMCPCLILogin) || !config.allowsClientRedirect(text(row["redirect_uri"]), text(row["registration_hash"])) {
		return nil
	}
	grant := &cliGrant{credentialID: text(row["id"]), expiresAt: text(row["expires_at"])}
	grant.user, grant.connectionID, grant.clientName = text(row["user_id"]), text(row["connection_id"]), text(row["client_name"])
	grant.clientLabel = config.clientLabel(grant.clientName, text(row["redirect_uri"]))
	grant.types, grant.projects, grant.personal = types, stringsOf(row["project_ids"]), flag(row["personal_cloud"])
	grant.write = flag(row["write"]) && config.cliWrites(row, types)
	return grant
}

// cliWrites reports whether a connection's thencee sign-ins created with write
// access may save. Live authentication and the connections list both use it,
// so the list shows the access each sign-in has.
func (s *hostedMCPSettings) cliWrites(connection Object, types []string) bool {
	return flag(connection["write_granted"]) && includes(types, hostedMCPCLIWrites) &&
		s.allowsClientRedirect(text(connection["redirect_uri"]), text(connection["registration_hash"]))
}

// cliLoginOff answers a credential while CLI sign-in is turned off. A live
// sign-in learns why it can't be used, so it isn't mistaken for a revocation.
// Any other credential gets the usual 401 and learns nothing.
func (a *API) cliLoginOff(ctx context.Context, credential string) error {
	config := a.Settings.hostedMCP
	live, err := a.Store.read(ctx, func(q *Queries) any {
		row := q.One(`select c.redirect_uri,d.registration_hash from orka.cli_credentials k
			join orka.hosted_mcp_connections c on c.id=k.connection_id join orka.hosted_mcp_clients d on d.id=c.client_id
			where k.token_hash=$1 and k.revoked_at is null and k.expires_at>now() and c.revoked_at is null`, cliCredentialHash(credential))
		return row != nil && (config == nil || config.allowsClientRedirect(text(row["redirect_uri"]), text(row["registration_hash"])))
	})
	if err != nil {
		return err
	}
	if !flag(live) {
		return cliInvalidCredential()
	}
	return cliLoginUnavailable()
}

// cliCredentialRoute reports the caller's own credential, or signs it out.
func (a *API) cliCredentialRoute(r *http.Request, grant *cliGrant) (any, error) {
	if grant == nil {
		return nil, &HTTPError{Status: 404, Message: "Not found"}
	}
	if r.Method == http.MethodGet {
		return Object{"credentialId": grant.credentialID, "expiresAt": grant.expiresAt, "accountId": grant.user, "grant": grant.view()}, nil
	}
	_, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		q.Exec("update orka.cli_credentials set revoked_at=now(),revoked_reason='logout' where id=$1 and revoked_at is null", grant.credentialID)
		return nil
	})
	if err != nil {
		return nil, err
	}
	log.Printf("cli_logout credential=%s", grant.credentialID)
	return Object{"revoked": true}, nil
}

// cliHandoff opens a team session for thencee. The default is the Markdown
// handoff. A client that explicitly asks for a session copy gets readable turns.
// Both need sessions consent. The raw session files have a separate grant.
func (a *API) cliHandoff(w http.ResponseWriter, r *http.Request, grant *cliGrant) (any, error) {
	if grant == nil {
		return nil, &HTTPError{Status: 404, Message: "Not found"}
	}
	copySession := strings.EqualFold(strings.TrimSpace(r.Header.Get("Accept")), cliSessionCopyType)
	if !copySession && !grant.allows("session") {
		return nil, cliNotGranted("This thencee sign-in doesn't include sessions.")
	}
	raw, err := readBytes(w, r, 4096)
	if failure, ok := err.(*HTTPError); ok && failure.Status == http.StatusRequestEntityTooLarge {
		// Tell a large request from a session over the reading limit.
		failure.Code = "request_too_large"
	}
	if err != nil {
		return nil, err
	}
	value, err := decode(raw)
	if err == nil {
		value, err = ValidateContract("cliHandoffRequest", value)
	}
	if err != nil {
		return nil, &HTTPError{Status: 400, Code: "invalid_request", Message: "Invalid request"}
	}
	input := object(value)
	project, id := strings.ToLower(text(input["projectId"])), text(input["sessionId"])
	origin, err := canonicalOrigin(a.Settings.PublicURL)
	if err != nil {
		return nil, err
	}
	reader := Reader{a.Store, grant.user, origin}
	w.Header().Add("Vary", "Accept")
	open := func(q *Queries, current *cliGrant) any {
		// The grant has admitted the project. From here the member's own
		// access applies, narrowed to the grant's kinds as in Hosted MCP.
		defer q.asAccount()()
		kinds := current.kinds()
		// An item the sign-in can't open gets 404, whatever else the request says.
		session := reader.resource(q, project, id)
		if session == nil || !q.Require(includes(kinds, policyClass(session)), 404, "Source unavailable") ||
			!q.Require(text(session["kind"]) == "session", 400, "Choose a session for sessionId") ||
			!q.Require(input["expectedRevision"] == nil || number(input["expectedRevision"]) == number(session["revision"]), 409,
				"Session changed since expectedRevision. Leave expectedRevision out to open its latest revision.") {
			return nil
		}
		if copySession {
			return a.Store.cliSessionCopy(q, session)
		}
		handoff := reader.handoff(q, project, Object{"sessionIds": []string{id}, "goal": "Continue " + text(session["title"])}, kinds, true)
		if handoff == nil {
			return nil
		}
		return Object{"filename": handoff["filename"], "markdown": handoff["markdown"], "sources": handoff["sources"], "starterPrompt": handoff["starterPrompt"]}
	}
	if !copySession {
		return reader.scoped(r.Context(), project, func(q *Queries) any { return open(q, grant) })
	}
	result, err := a.Store.transaction(r.Context(), func(q *Queries) any {
		current := a.lockCLISessionCopyGrant(q, grant, project)
		if current == nil {
			return nil
		}
		return open(q, current)
	})
	if result != nil && err == nil {
		w.Header().Set("Content-Type", cliSessionCopyType)
	}
	return result, err
}

// Lock the connection before the credential, as account revocation does.
// Project access changes take the project lock before editing access. Reread
// the grant after acquiring these locks so a request cannot use what it saw
// before waiting for any of them.
func (a *API) lockCLISessionCopyGrant(q *Queries, original *cliGrant, project string) *cliGrant {
	connection := q.One(`select id from orka.hosted_mcp_connections
		where id=$1 and user_id=$2 and revoked_at is null for share`, original.connectionID, original.user)
	if connection == nil {
		q.Check(cliInvalidCredential())
		return nil
	}
	credential := q.One(`select id from orka.cli_credentials
		where id=$1 and connection_id=$2 and user_id=$3 and revoked_at is null for share`, original.credentialID, original.connectionID, original.user)
	if credential == nil {
		q.Check(cliInvalidCredential())
		return nil
	}
	membership := q.One(`select p.id from orka.projects p join orka.members m on m.project_id=p.id and m.user_id=$2
		where p.id=$1 for share of p,m`, project, original.user)
	if membership == nil {
		deniedNotMember.refuse(q)
		return nil
	}
	row := q.One(cliGrantSelect+`
		where k.id=$1 and k.connection_id=$3 and k.user_id=$4 and k.revoked_at is null
		and k.expires_at>clock_timestamp() and c.revoked_at is null`,
		original.credentialID, a.Settings.hostedMCP.projectIDs, original.connectionID, original.user)
	current := a.cliGrantForRow(row)
	if current == nil {
		q.Check(cliInvalidCredential())
		return nil
	}
	if !current.allows("session") {
		q.Check(cliNotGranted("This thencee sign-in doesn't include sessions."))
		return nil
	}
	q.ctx = context.WithValue(q.ctx, cliGrantKey{}, current)
	a.Store.member(q, current.user, project)
	if q.err != nil {
		return nil
	}
	return current
}

func (s *Store) cliSessionCopy(q *Queries, session Object) []byte {
	messages := s.readSession(q, session)
	turns := make([]SessionMessage, 0, len(messages))
	for _, message := range messages {
		if (message.Role != "user" && message.Role != "assistant") || trim(message.Text) == "" {
			continue
		}
		// Legacy session files can contain credentials in readable text.
		// Use the existing handoff detector and omit that turn's content.
		if handoffHasSecret(message.Text) {
			message.Text = handoffRedacted
		}
		turns = append(turns, message)
	}
	if !q.RequireCode(len(turns) != 0, http.StatusUnprocessableEntity, "session_empty", "Session has no readable conversation") {
		return nil
	}
	return encodeCLISessionCopy(q, session, turns, cliSessionCopyLimit)
}

func encodeCLISessionCopy(q *Queries, session Object, turns []SessionMessage, limit int) []byte {
	body := jsonBytes(Object{"projectId": session["projectId"], "sessionId": session["resourceId"], "revision": session["revision"], "turns": turns})
	if !q.RequireCode(len(body) <= limit, http.StatusRequestEntityTooLarge, "session_copy_too_large", "Session copy exceeds the 64 MiB response limit.") {
		return nil
	}
	return body
}

// hostedMCPListedConnection keeps a connection on the connections page while
// it is unrevoked and either its MCP access or one of its thencee sign-ins lasts.
const hostedMCPListedConnection = `c.revoked_at is null and (c.expires_at>now() or exists(select 1 from orka.cli_credentials k
	where k.connection_id=c.id and k.revoked_at is null and k.expires_at>now()))`

// cliLoginsByConnection lists an account's live thencee sign-ins by connection, newest first.
func cliLoginsByConnection(q *Queries, user string) map[string][]Object {
	logins := map[string][]Object{}
	for _, row := range q.Rows(`select id,connection_id,label,platform,write,created_at as "createdAt",expires_at as "expiresAt",last_used_at as "lastUsedAt"
		from orka.cli_credentials where user_id=$1 and revoked_at is null and expires_at>now() order by created_at desc`, user) {
		connection := text(row["connection_id"])
		delete(row, "connection_id")
		logins[connection] = append(logins[connection], row)
	}
	return logins
}

// revokeCLILogin signs out one of the account's thencee sign-ins.
func revokeCLILogin(q *Queries, user, id string) bool {
	return q.Require(q.Exec(`update orka.cli_credentials set revoked_at=now(),revoked_reason='revoked'
		where id=$1 and user_id=$2 and revoked_at is null`, id, user) == 1, 404, "thencee sign-in unavailable")
}

// revokeAccountCredentials ends every Hosted MCP connection and thencee sign-in
// of an account, for account deletion.
func revokeAccountCredentials(q *Queries, user string) {
	q.Exec("update orka.hosted_mcp_connections set revoked_at=coalesce(revoked_at,now()) where user_id=$1", user)
	q.Exec("update orka.cli_credentials set revoked_at=now(),revoked_reason='account' where user_id=$1 and revoked_at is null", user)
	q.Exec("delete from orka.cli_tickets where user_id=$1", user)
}
