# Authentication and deployment

Managed deployments can use one GitHub App for sign-in and repositories, with Email
addresses read and selected-repository Metadata/Contents read. Existing OAuth
registrations remain supported during the [explicit single-app migration](github-repositories.md);
verify existing-account continuity and native PKCE before switching credentials.

GoTrue owns accounts, password hashes, OAuth state, verification tokens and sessions. Orka's API exposes only the allowed authentication routes and checks project membership separately. Resend is a delivery adapter. The managed origin is `https://api.tryorka.ai`; DNS, TLS, OAuth registration and a verified sender must be provisioned before that origin is usable.

## Managed configuration

Create `deploy/ec2/.env` from its example, keep it private (0600), and fill the domain, separate random database passwords, JWT secret and these settings:

```dotenv
DOMAIN=api.tryorka.ai
COMPOSE_FILE=compose.yml:../cloud/compose.yml
ORKA_IMAGE=ghcr.io/whysosaket/orka-api:0.2.0
DEPLOYMENT_MODE=cloud
GITHUB_CLIENT_ID=<OAuth App ID>
GITHUB_CLIENT_SECRET=<OAuth App secret>
RESEND_API_KEY=<sending key>
RESEND_FROM=Orka <login@your-verified-domain.example>
SEND_EMAIL_HOOK_SECRET=<v1,whsec_ plus 32 random base64 bytes>
DISABLE_SIGNUP=true
PASSWORD_ENABLED=true
```

Use a GitHub App with callback `https://api.tryorka.ai/auth/callback` and Email addresses read; use a separate registration for staging. The same app handles repository access through selected-repository installation consent. Existing OAuth registrations remain during the documented migration. Verify the sender domain in Resend and disable link tracking for auth mail. Generate the shared hook secret with `printf 'v1,whsec_'; openssl rand -base64 32`. The overlay enables the signed hook at `https://<DOMAIN>/auth/hooks/send-email` and requires provider secrets. It preserves the same Compose project, persistent paths and migration lineage. Do not start two stacks against one PostgreSQL data directory.

Run `npm run deploy:check -- deploy/ec2/.env --cloud`, then the deployment runbook. `DISABLE_SIGNUP=true` requires operator-provisioned accounts; set it to false only when registration is intended. `PASSWORD_ENABLED=false` blocks password grants in the API and removes the advertised capability; refresh remains available to existing sessions.

### Dashboard administration

The managed Dashboard checks the current verified GoTrue email before opening
Releases, Health or Manage. Each area has its own access level. View opens the
area and Manage also allows changes. Project roles are independent of these
permissions. The owner, a staff account that only Orka Cloud's managed build
sets, has permanent Manage access to Releases, Health and Manage, and View
access to Metrics, when signed in with its verified email. A server built from
the public source has no owner.

In Manage, administrators can save a grant for a verified email. The person
receives the grant when signed in with that verified address. Delegated
administrators can edit other grants when they hold at least the target's
current and requested access in each area. Their own grant and the owner's
grant are protected. Set all three areas to None to revoke access.

### Desktop release administration

Set `ORKA_DESKTOP_UPDATE_PUBLIC_KEY` in the managed host environment to the
raw base64 Ed25519 public key already trusted by packaged Macs. The private
release key stays in the protected desktop publishing workflow. Use a separate
key for a disposable test stack. Install the compatible API before enabling the
Dashboard controls and use the same key in the API and desktop test build.

The Dashboard calls `/internal/dashboard/v2/desktop-updates/admin` using the
existing bridge and its signed-in user's session. Releases Manage can stage a signed build,
set its early-access email list, start or pause early access, and approve it for
public distribution. A paused candidate may be replaced with a higher version.
Public approval is permanent in the Dashboard and release withdrawals continue
through the signed desktop policy. Every change uses the displayed revision and
records an audit event in the same database transaction.

The Releases console suggests up to 50 recent testers to admins with Releases
Manage. Only the active release's saved allowlist grants early access.

The protected `macos-update-publishing` workflow in `quaylabshq/orka` can also
stage its signed manifest automatically. The API checks the GitHub Actions
OIDC issuer, repository, workflow, branch, and environment. A new build is saved
as a draft when another draft or early-access release is active. Pause the active
early-access release before activating a newer draft.

To enable automatic public publication, set `ORKA_DESKTOP_UPDATE_ACTIONS_TOKEN`
in the managed host environment and restart the API. Use a private fine-grained
GitHub token restricted to `quaylabshq/orka` with repository Actions write
permission. Dashboard approval queues the protected promote workflow. The
Dashboard shows the run and reports the release live once the signed public feed
contains the approved version and archive SHA-256. Feed verification expires after
two minutes without a valid observation. Use Retry after a failed run.
The existing manual promotion workflow remains available when the token is absent.

## OSS password sign-in

The self-hosted API advertises password sign-in, accepts password and refresh
grants, and leaves public signup disabled. The administrator provisions users
with `sh ./orka-server user user@example.com` and shares the generated
password privately. See [self-hosting](../SELF_HOSTING.md) for account and
credential management. Optional GitHub repository connections are independent
of sign-in.

Before upgrading an instance that previously allowed GitHub or email-link
sign-in, use GoTrue’s [admin user update operation](https://supabase.com/docs/reference/javascript/auth-admin-updateuserbyid)
to set a password on each affected account’s existing user ID. Perform the
update with service-role authorization over the private GoTrue connection.
Verify the password login with the same user ID before upgrading so the user
retains their memberships and content.

## Link and code flow

Project invites also have a browser entry point, separate from authentication.
With `PUBLIC_URL` configured, `/v2/invites` retains `token` and adds
`url: <PUBLIC_URL>/join/<token>`. The anonymous GET/HEAD preview never consumes
the invite or creates membership; it displays an escaped project name and an
explicit **Join project** link carrying the configured service origin. No script,
third-party resource, caching or indexing is allowed, and the page never sends
the invite link as a referrer. Invalid links return 400 and expired, consumed,
or archived-project invites return 410.
Only authenticated `/v2/join` redeems an invite, with the existing single-use,
expiry, governance and membership rules. Both editions share the implementation.
Signed-out desktop clients can preview a usable invite with
`POST /v2/invites/preview` and `{token}`. It returns `{projectName, expiresAt}`;
malformed tokens return 400 and every unusable state returns the same 410, so it
cannot be used to probe tokens. The token stays in the request body, so it never
appears in a URL or access log. The response omits the invited email, inviter and
project id, and previewing never consumes the invite.
Without `PUBLIC_URL`, responses remain token-only for desktop compatibility.
Deploy this backend with the updated desktop for service-bound browser handoff;
older desktops continue using `token`. No migration or provider changes are needed.

On a server without the dashboard whose accounts sign in with a password, the
page also joins in the browser, and `GET /v2/instance` advertises
`browserJoin: 1`. The visitor signs in on the page with their email and
password. The sign-in lasts ten minutes and works only on that invite's page.
The page then shows the role the invite gives, and **Join project** joins with
the rules of `/v2/join`. Because the page shows the role, as the dashboard
does, it joins projects with resource permissions; a desktop too old for them
still can't use one. An invite sent to an email address still needs that
account's verified email. Like the Hosted MCP consent page, the page posts its
forms to itself and refuses other origins, and joining needs a proof of the
signed-in account. These pages send only their origin as the referrer, so the
posts keep their `Origin` header. A member sees their role and whether
assistants can reach the project. Until they join, the link that opens Orka
stays on the page.

1. Native Orka generates a random verifier, retains it in the initiating profile's Keychain for ten minutes and sends only its S256 challenge with the email to `/auth/otp`.
2. GoTrue issues a short-lived token and delivers via SMTP or the timestamped, signed email hook. The API verifies the hook before calling Resend with an idempotency key.
3. Desktop email includes a link to `/auth/confirm` and a numeric code. GET renders the confirmation without consuming the token. **Continue to Orka** submits a same-origin form. The page uses no scripts, analytics or caching. Its origin-only referrer policy preserves the form's Origin without exposing the email URL. Older direct `/auth/verify` links remain supported.
4. The verified page offers **Open Orka** with an intermediate code on the fixed `orka://auth/callback` route and the validated originating profile, when present. Orka exchanges it with the stored verifier. If the browser blocks the handoff, the same page can open the app again.
5. Users can instead enter the numeric code from the email in the requesting desktop. The client shows this option when the API advertises `auth.emailCode`. GoTrue verifies the email and code independently of the PKCE exchange, and using either method consumes the email credential. For an expired, used or canceled attempt, request a new email. React never receives the verifier or session tokens.

GoTrue rotates refresh tokens. Back/cancel clears native pending authentication. Profiles remain internal and are not shown in product UI. GitHub returns through the same PKCE/session boundary. We retain GoTrue's verified-identity policy; the API never merges users by an email supplied by the client. Manual identity-link endpoints are not exposed. Verify real OAuth consent and same-email provider behavior in staging with the configured GitHub app before public signup.

Unknown/disabled-signup email requests have the same success response; delivery failures and throttling remain actionable. Per-email resend cooldown is 60 seconds and email volume is limited by GoTrue. `GOTRUE_RATE_LIMIT_HEADER=X-Orka-Client-IP` enables its per-client verification/OTP/refresh limits. The API always supplies this header, including for the password forms on its own invite and Hosted MCP pages, from the socket, or the final forwarded address when `TRUST_PROXY=true`. Production Compose enables trust only because API ports are private behind Caddy, which sanitizes forwarding headers. Keep direct development/API listeners at `TRUST_PROXY=false`; do not expose a trusted API port publicly.

`RESEND_API_URL` is only an explicit test/provider endpoint override; production leaves it unset. Tests use a capture provider and a loopback hook bridge because GoTrue forbids non-local plain HTTP hooks. Production always uses the configured public HTTPS hook.

Sources: [GoTrue v2.196.0](https://github.com/supabase/auth/tree/v2.196.0), [PKCE](https://supabase.com/docs/guides/auth/sessions/pkce-flow), [send-email hook](https://supabase.com/docs/guides/auth/auth-hooks/send-email-hook).

## Optional Orka Cloud dashboard

Set `DASHBOARD_URL` and `DASHBOARD_PROXY_SECRET` on the managed API to
enable the private Vercel application and advertise its origin as
`auth.browserOrigin` in `/v2/instance`. The dashboard server uses the shared
secret over HTTPS to call the allowlisted routes at `/internal/dashboard`.
The API retains the native password, OTP request, PKCE exchange, refresh, and
email hook endpoints. It accepts web PKCE returns from the authenticated bridge
at the configured `/auth/session` route with a fixed-format transaction ID.
GoTrue remains the OAuth and session authority. Add the dashboard’s
`/auth/callback` to the existing GitHub App before changing the GoTrue callback.

Desktop invite URLs retain the service origin so existing desktop versions can
paste them directly. Browser visits redirect to the dashboard, which requests a
read-only preview and links back to the original service. The API also
advertises `browserJoin` and accepts `POST /v2/join` from the bridge, so a
signed-in visitor can join on the dashboard with the same rules as the desktop.
Connector tools use
the signed-in desktop; existing API browser entry URLs for ordinary authentication
continue to work. Self-hosted project invite pages continue to use the API,
which joins in the browser itself ([Link and code flow](#link-and-code-flow)).

## Desktop connector authentication

The Orka desktop session is the only plugin account. An installed plugin starts
a local MCP helper which talks to the running desktop broker. The desktop owns
connector approval, scopes, native Keychain credentials and session refresh. The
helper receives tool results, never the native bearer or refresh token. Changing
account, service, signing out or resetting the desktop invalidates the local
connector approval; the user reconnects in Orka.

The desktop uses its current native bearer for `GET /v2/connector/tools` and
`POST /v2/connector/tools` with `{name, arguments}`. The inventory lists the 18
shared tool schemas and their `orka.read`, `orka.write` or `orka.manage` scope.
Orka Cloud adds the separately approved `orka.feedback` scope for product reports.
The desktop enforces the approved scope before forwarding. The API derives the
account solely from native authentication and reuses the same shared tool
handlers, project membership, source restrictions, current permissions, revision
checks, review workflows and operation receipts. Caller-supplied account IDs
cannot select another identity. Successful calls return `{content,
structuredContent}`; arrays are wrapped in `{items}`. Failures retain ordinary
HTTP status codes and `{error}` messages. Results contain no credentials.

`/v2/instance` advertises `desktopConnector:1`. Both server editions expose the
same contract with no new provider, migration or configuration requirement.
`PUBLIC_URL` supplies the canonical service origin for source references. The
old `MCP_ENABLED` variable is ignored and cannot restore remote access.

Remote MCP and its independent OAuth account are retired. `/mcp`, `/authorize`,
`/register`, `/token`, `/revoke`, `/mcp/connect`, OAuth discovery metadata and the
unreleased `/v2/plugin/connection` handoff/proof routes return HTTP 410 with
`error: desktop_required` and instructions to reconnect through Orka desktop.
Old remote access and refresh tokens cannot authenticate native tool endpoints.
Neither can thencee CLI credentials, which work only on the `/v2` routes listed
under [thencee CLI sign-in](#thencee-cli-sign-in).
Existing OAuth database records remain dormant for upgrade compatibility; the
unreleased connection-proof migration is not shipped. Ordinary desktop,
provider and Dashboard login and existing `/v2` data/sync routes are preserved.
Historical `/mcp/source/<project>/<resource>` links still open a static desktop
resource landing page without exposing source content or a connector login.

## Project email invitations

The desktop prefers email when `/v2/instance` advertises `invites.email`.
`POST /v2/invites` accepts an optional `email` and returns `{ sent: true, email }`
after the provider accepts delivery. Omitting email retains `{ token, url? }` and
the existing single-use joining-link flow. Missing delivery configuration falls
back to joining links; delivery errors preserve that option.

When `/v2/instance` advertises `invites.knowledgeRoles`, `POST /v2/invites` also
accepts `knowledgeRole`, `contributor` or `consumer`. The invite keeps it, the
invite preview returns it and the seat receives it on joining. A project that
uses [knowledge roles](compatibility.md#knowledge-roles) refuses an invite
without a role with 422, unless a pending invite to the same email chose one.

The Go server reuses `PUBLIC_URL` and the configured delivery adapter. Managed
services use `RESEND_API_KEY`/`RESEND_FROM`; self-hosted services use `SMTP_HOST`,
`SMTP_PORT` (default 587), `SMTP_FROM`, and optional `SMTP_USER`/`SMTP_PASSWORD`. The shared Compose definition passes
SMTP settings to both GoTrue and the API. Port 465 uses implicit TLS; other ports
negotiate STARTTLS when available. No new provider keys or desktop secrets are
introduced, and project invitations do not require magic-link sign-in. See
[email delivery](email-delivery.md) for the settings that select the provider and
from address, and for the DNS records receiving mail providers check.

Migration `003_email_invitations.sql` adds a nullable recipient and delivery
cooldown records. Existing links keep a null recipient. Email invitations require
the matching confirmed account email from GoTrue, expire after 24 hours, and are
consumed only by authenticated joining after sharing review. Previewing an email
link does not accept it. Send attempts are limited to one per recipient/project per
minute and 30 per project per hour; consumption does not reset them. Invitations
and cooldowns commit before contacting the provider. A resend replaces older links
only after the provider accepts it. If the provider rejects the resend, the old
links remain valid and the rejected link is removed. If acceptance is unclear,
both links stay valid until expiry or a successful resend. A failed first send
keeps its token. Retry after the cooldown or use a joining link. Provider
acceptance does not prove mailbox delivery.

Invitations retain the configured signup policy and do not provision or merge
accounts. With signup disabled, operators still create accounts. Deploy the Go
backend/migration before the desktop. Before downgrading to older joining code,
revoke outstanding email invitations so recipient restrictions cannot be bypassed.

## Hosted MCP

Orka Cloud serves Hosted MCP at `/mcp/hosted` and advertises `hostedMcp: 1`.
`/v2/instance` names the endpoint to connect to in `hostedMcpServer`, and a
signed-in desktop can read its account's connections, but not change them, at
`GET /v2/hosted-mcp/connections`. See
[Hosted MCP server for desktops](compatibility.md#hosted-mcp-server-for-desktops).
The endpoint uses stateless Streamable HTTP. Clients can read approved data,
including revision-pinned skill files, and use write tools covered by their grant.
OAuth access tokens work only at their authorized resource.
The desktop connector continues to use the signed-in Mac. Older MCP and OAuth
routes and credentials remain retired.

Deploy a Dashboard that supports `/connections` and `/connections/authorize`,
then apply the API migrations. On managed production, dispatch the managed
deploy workflow with `hosted_mcp=open` to accept compatible clients through
dynamic OAuth registration. Use `hosted_mcp=enable` with the production
environment variable `HOSTED_MCP_REDIRECT_URIS` to limit clients to the
configured callbacks. The workflow installs the configuration after the candidate
passes public checks. Use `hosted_mcp=disable` to close access.

The API uses the following Compose settings.

- `ORKA_HOSTED_MCP_ENABLED=true` defaults to false. Managed cloud mode
  requires a configured Dashboard bridge and `PUBLIC_URL`. Self-hosted
  installations require `PUBLIC_URL` and use built-in password sign-in,
  consent, and revocation at `/hosted-mcp/consent` and `/hosted-mcp/connections`.
- On managed Cloud, `ORKA_HOSTED_MCP_OPEN_REGISTRATION=true` allows clients to
  register HTTPS or HTTP loopback callbacks. Authorization must exactly match a
  callback returned by registration. Clients must support public OAuth
  registration and S256 PKCE.
- `ORKA_HOSTED_MCP_REDIRECT_URIS` lists trusted callbacks separated by commas.
  It is required in allowlisted mode, including self-hosted, and optional in
  managed open mode. In open mode Orka labels other callbacks as unverified.
  Denying an unverified client keeps the browser on Orka.
  In allowlisted mode, dynamic registration keeps the well-formed callbacks
  that match the configured list. At least one match is required.
- `ORKA_HOSTED_MCP_CIMD_URLS` optionally lists exact HTTPS Client ID Metadata
  Document URLs on the API host. Metadata clients must use callbacks declared by
  their documents and listed in `ORKA_HOSTED_MCP_REDIRECT_URIS`, including when
  ordinary dynamic registration is open. Remove the document or callback from
  its allowlist to stop access from those metadata clients.
- `ORKA_HOSTED_MCP_PROJECT_IDS` preserves operator-configured teams from
  earlier installs. A project owner's explicit setting takes precedence.
- `ORKA_HOSTED_MCP_CLI_LOGIN=true` lets connections sign in the thencee CLI. It
  defaults to false and requires Hosted MCP. See
  [thencee CLI sign-in](#thencee-cli-sign-in).
- `ORKA_THENCEE_PACKAGE` names the published thencee npm package and version
  range that the `sync` and `create_cli_login` commands run with `npx -y`, such
  as `thencee@^0.2`. It is unset by default and requires Hosted MCP. While it is
  unset, or CLI sign-in is off, `sync` returns no command, and while it is
  unset, `create_cli_login` keeps the `npx thencee login` command below. While
  it is set and CLI sign-in is on, `GET /v2/instance` names it as
  `hostedMcpServer.thenceePackage`.
- `ORKA_HOSTED_MCP_SKILLS_EXTENSION=true` also answers clients that speak MCP
  revision 2026-07-28, and serves team skills to them through the MCP Skills
  extension. It defaults to false and requires Hosted MCP. See
  [MCP revision 2026-07-28](#mcp-revision-2026-07-28).

New projects have team access on. Project owners can turn it off or back on
from Cloud connections. Members then
can narrow the eligible projects in Advanced permissions when authorizing an
agent. Disabling a project
removes it from existing grants. Re-enabling a project requires fresh consent
to give an agent access again. A connection's owner can also choose its team
projects again later, for example after joining a project: confirming the
complete list is fresh consent to each listed project, and the connection keeps
only those. Self-hosted servers offer this as **Choose projects** at
`/hosted-mcp/connections`. Authorization for Only me items is independent.
Projects created before team access was on by default stay as they were until
an operator runs the one-time
[script for existing projects](../deploy/ec2/README.md#hosted-mcp-for-existing-projects).

Clients discover the issuer from
`/.well-known/oauth-protected-resource/mcp/hosted`. Issuer metadata is served
at `/.well-known/oauth-authorization-server/hosted-mcp`. The new endpoints under
`/hosted-mcp/oauth/` use authorization code and S256 PKCE, with issuer identification, single-use codes,
15-minute access tokens and rotating refresh tokens. For 60 seconds after each
rotation, a retry with the previous refresh token can recover the same token
pair for the same client, resource, and access scope. Recovery starts with the
first rotation on an upgraded API and requires the retry to reach an upgraded
API. Reuse of an older refresh token or reuse after that window revokes the
connection. The connection expires after 30 days. Users sign in to their existing
Orka Cloud account in Dashboard,
select eligible projects or their Only me items and the data types to expose, and
can revoke the connection from the same browser. A connection that includes
Only me items reads the user's Only me items from all their projects, not only
the selected ones, in the same lists as the team's items, each labelled with
its audience. See
[Hosted MCP: Team and Only me items in one list](compatibility.md#hosted-mcp-team-and-only-me-items-in-one-list).
The bearer challenge points
clients to protected-resource metadata, which advertises `orka.read` and
`orka.write`. Dynamic registration and new authorization requests default to both scopes when the
client omits `scope` or sends an empty value. An explicit `orka.read` request
offers only read access.
Users approve the connection and can narrow its permissions. Existing grants
keep their approved scopes. Each call checks the grant and any applicable
membership and resource permissions.
Hosted MCP consent selects session conversations by default. Enable session tool
calls and results under Advanced permissions to share them. A connection
granted both `sessions` and `session_tools` can use `get_session_tools` to read
saved tool records one at a time at the exact session revision. Only compact private and team snapshots that included
tool details when saved are eligible. Project updates require a request
that includes `orka.write` and an approved selection of `context`,
`propose_updates`, and at least one team project. With that consent, the token
response includes `orka.read orka.write` and the tool catalog includes
`create_memory` and `update_plan` for the selected team projects. Enable
**Update existing Team memories** separately to add `update_memory`. The
`update_memories` consent requires `propose_updates` and `context`. People
with an existing grant reconnect and select the new permission. Project
permissions decide whether changes publish directly or go to review. A call
gets the lowest of the grant, the account's
[knowledge role](compatibility.md#knowledge-roles) and any rule on the item, so
a consumer's write is refused. `list_projects` and `list_team_members` include
`knowledgeRole`. Read-only
requests and existing grants retain `orka.read`. A refreshed token can include
writes only within the original consent and while a selected team project
remains active. Disabling team access removes that project's write eligibility.

The Hosted text tools accept `audience: "personal"` explicitly on a connection
that includes Only me items and has approved **Save changes to Only me items**
(`write_private_items`). Existing connections can reconnect to approve it.
On a self-hosted server, the Hosted MCP consent page offers these changes
under Advanced permissions. Each text write permission starts unchecked.
`create_memory` then saves to the signed-in
account. `update_memory` and `update_plan` replace text in an Only me item in
the selected project at its current revision. These calls still require their
respective write permissions, and the account and project must allow Only me
saving through MCP. Sponsored agent seats use the Team audience.

On the managed service, enable **Browser handoffs** in Advanced permissions
to use `list_handoffs`. It lists active personal handoffs for the selected
Private Cloud destination and active handoffs in the selected projects. Its
links require sign-in. Enable **Create browser handoffs** separately on a
connection that requests `orka.write` to use `create_handoff`. The tool uses
the browser handoff creation rules and publishes only the redacted content
supplied in the call, so a [consumer](compatibility.md#knowledge-roles) can't
create a project handoff. Existing project and Inbox write approvals do not
allow browser handoff creation.

The `inbox` data type allows `list_inbox_messages`, `read_inbox_message`,
and `list_inbox_replies` for the selected destinations. A request that includes
`orka.write` can also receive `manage_inbox` with the user's consent.
That adds `send_inbox_message`, `update_inbox_message`, and
`reply_to_inbox_message` for the granted inboxes. On an open handoff,
`read_inbox_message` gives write-capable connections eligible `assignableAgents`
from the same account. To assign the handoff, call `update_inbox_message` with
`action: "assign"`, the message `id`, its `expectedRevision`, and the chosen
connection ID as `agentConnectionId`.
The user can select their Only me items, eligible team projects, or both. Pausing
MCP access to Only me items or disabling a team project removes that inbox from
the running connection. `send_inbox_message` accepts an optional display
`author` and structured `metadata`. Item reads include server-resolved team
project metadata and the signed-in sender's `authorName`. Replies inherit the
message's destination and attribute the signed-in sender. Both write tools accept
optional `images` as described in [Cloud inbox](compatibility.md#cloud-inbox).
Message text, replies, and custom metadata are reference material for the agent's
current task.

Inbox responses include `sourceAgent` when known. Hosted MCP uses a recognized,
operator-approved OAuth callback when one identifies the client. Other clients
can provide a lowercase agent ID as `sourceAgent`, such as `codex` or
`opencode`, when sending a message or
reply. If omitted, Orka uses a lowercase ID derived from the registered client
name when possible. This default is reported attribution. `get_profile` shows
the connection's default Inbox attribution and whether Orka verified it from
the callback. The signed-in account remains visible and its grant controls access.

Every connection lists `get_sync_status`. It reports the account's Orka apps
and thencee machines with their latest runs and recent sync requests. For each
granted project it gives the user's seat and knowledge role, the 20 oldest
open session conflicts the user can read, pending reviews and held memories,
within the connection's data types. Its `contributions` list the account's
latest 50 upload receipts in the connection's projects and kinds. Only me
receipts require Only me access. `sync` asks the account's running Orka apps
to sync the connection's projects, or the one named. Only a connection with
write access and a team project lists it, and one that asked only for `orka.read`
doesn't. A request shares nothing itself: each app shares only what its
settings share, and only downloads the projects the user consumes. The answer's
`publishes` is `false` when the user consumes every requested project or no
app was asked, and `app_settings` otherwise. With
`ORKA_THENCEE_PACKAGE` set and thencee sign-in on, `sync` also returns a
thencee command that syncs the assistant's own machine. It never returns a
ticket. The command passes `--json`, so thencee prints one JSON object and
never stops at a question, such as whether to allow a changed skill script.
The tool's instructions tell the assistant to read that JSON, and to ask the
user to run `thencee approve <skill>` in their own terminal for scripts thencee
held, never approving them itself.
[Sync requests](compatibility.md#sync-requests) gives the limits.

The `initialize` instructions start with how many of the granted projects the
user contributes to and consumes, and when to call `sync`, or `get_sync_status`
without write access, within the first 512 characters. They never name a
project, because members choose project names and the instructions are a
trusted channel; `list_projects` gives each project's name and role. A
connection that reads skills is also told to load the team's skills at the start
of a task. A connection without team projects keeps the earlier instructions.

Test each client's actual authorization, tool calls and reconnect on staging
before enabling its callback in production.

### Standalone endpoint on managed EC2

The managed rollout can serve `https://mcp.tryorka.ai/mcp` from a dedicated
Compose service on the existing EC2 host. Its protected-resource discovery
points to the existing API OAuth issuer. The API owns the grants and resource
permissions and receives MCP requests over an authenticated Docker-network
route. Keep the gateway key in the private deployment environment.

For a first rollout, set the GitHub production environment variable
`HOSTED_MCP_PUBLIC_URL` to the full HTTPS URL ending in `/mcp`. Run the managed
deployment workflow with `standalone_mcp=stage`. Point the domain's DNS record
at the EC2 Elastic IP and verify Caddy's certificate, OAuth discovery, and the
MCP authorization challenge. Run the workflow with `standalone_mcp=prefer` to
use the new URL in Dashboard and in `/v2/instance` after the public HTTPS
check passes.

Interoperable clients authorize against the OAuth issuer discovered for the
requested endpoint. Codes and tokens are bound to that endpoint, including
when clients refresh them. Existing connections can keep using
`/mcp/hosted`. Connect again from the new URL to move a connection.
`standalone_mcp=disable` removes the standalone route.

### MCP revision 2026-07-28

MCP revision 2026-07-28 drops the `initialize` handshake. Each request carries
its protocol version and the client's capabilities in `params._meta`, and
repeats its method and the tool or resource it names in the `Mcp-Method` and
`Mcp-Name` headers. The MCP Skills extension needs this revision. Set
`ORKA_HOSTED_MCP_SKILLS_EXTENSION=true` to answer these clients beside the
`initialize`-based versions 2025-03-26, 2025-06-18 and 2025-11-25. On managed
production, dispatch the managed deploy workflow with
`hosted_mcp_skills_extension=enable` or `disable`. Self-hosted servers use the
same setting. Unlike thencee sign-in, the setting isn't advertised, and no
public check can confirm it, because Hosted MCP asks for a token before it
reads a request.

Tokens, grants and tools stay the same. A client gets the same tools, and the
same results from them, in either revision, and `server/discover` returns the
same instructions as `initialize`.

A connection that can read skills also gets the MCP Skills extension: a host
can list the team skills of the connection's projects, check each file against
its SHA-256 digest, and install them. Only team skills the user can read are
served. Only me skills aren't, and neither is a skill with a script.
[Compatibility](compatibility.md#mcp-revision-2026-07-28-in-hosted-mcp) lists
the methods, limits and errors, and which clients work with the setting on or
off.

### thencee CLI sign-in

A Hosted MCP connection can sign in the thencee CLI with the connection's own
access. Set `ORKA_HOSTED_MCP_CLI_LOGIN=true` to offer it; `/v2/instance` then
advertises `cliLogin: 1`. On managed production, dispatch the managed deploy
workflow with `hosted_mcp_cli_login=enable` or `disable`. Self-hosted servers
use the same setting.

Consent offers two data types. Neither is preselected on the self-hosted page.

- `cli_login`, shown as "Sign in the thencee CLI", requires a kind the CLI can
  read: `context`, `skills`, or `sessions` together with `session_tools`.
  Dashboard consent and the self-hosted page both refuse a choice without one
  and say which kinds to add.
- `cli_writes`, shown as "Save changes from the thencee CLI", requires
  `cli_login` and a request that includes `orka.write`. Like the other write
  types, a refreshed token keeps it only within the original consent.

A connection with `cli_login` lists the `create_cli_login` tool. It returns a
command for the user to run in their terminal:

```sh
npx thencee login --server https://api.tryorka.ai --ticket thencee_ticket_…
```

With `ORKA_THENCEE_PACKAGE` set, the command runs that package as the `sync`
command does, so the thencee that signs in is the one that syncs:

```sh
npx -y "thencee@^0.2" login --server https://api.tryorka.ai --ticket thencee_ticket_…
```

The ticket works once and expires after 10 minutes. `readOnly: true` signs
thencee in without write access, and `label` names the sign-in. A connection
holds at most 5 unused tickets, and an account can create 30 tickets an hour.

thencee exchanges the ticket at `POST /v2/cli/login` with
`{ticket, label?, platform?, clientVersion?}` and no `Authorization` header.
The response, HTTP 201, carries a `thencee_cli_` credential that lasts 30 days
and is not renewed, with its ID, expiry, account, server and current grant.
Exchanging a used ticket again returns `invalid_ticket`. Until cleanup removes
the ticket, a day after it expires, that also revokes the credential it
produced, and the message says the sign-in was signed out. A connection holds
at most 10 live sign-ins and an account 100. Sign-ins of a revoked connection
stop counting at once. An exchange over either limit
returns 429 with `sign_in_limit` and leaves the ticket unused, so the same
command works again once a sign-in is signed out and before the ticket
expires. `GET /v2/cli/credential` returns the sign-in's status and grant, and
`DELETE /v2/cli/credential` signs it out. Only hashes of tickets and
credentials are stored. While `ORKA_HOSTED_MCP_CLI_LOGIN` is off,
`/v2/cli/login` returns 404 and a live credential gets 403 with
`cli_login_unavailable`. An expired, revoked or unknown credential still gets
401.

Each request recomputes the grant from the connection: its active projects,
its Only me items, its data types and its write access. Leaving a project,
archiving it, its Owner turning team access off, and pausing MCP access to
Only me items all apply to the next request. Access is the member's own,
narrowed by the grant. `context` covers memories, instructions and plans, and
`skills` covers skills. Sessions need `sessions` and `session_tools`, because
synced session files hold tool records. The
grant's `kinds` and `write` describe it fully: thencee reads each listed kind,
and with `cli_writes` it also saves each one. It never saves a kind it can't
read, because a retry, an update or a reconcile reads the saved item back.
The one exception is opening a session as a handoff, which needs only
`sessions`, as Hosted MCP's `prepare_claude_handoff` does: a handoff holds the
conversation without tool records. So a sign-in with `sessions` but not
`session_tools` opens sessions though its `kinds` leaves out `session`. Its
pull leaves sessions out, and thencee can't call Hosted MCP, so the session IDs
come through the assistant's Hosted MCP connection, from `list_sessions`.
Project rules still decide whether a change publishes or waits for review.
thencee can submit suggestions, but can't decide requests or change project
rules.

The credential works only on these routes, and others return HTTP 403 with
`cli_route_unavailable`:

- `GET /v2/projects`, `/v2/projects/capabilities`, `/v2/profile`,
  `/v2/sync/pull`, `/v2/sync/receipts`, `/v2/cloud/private-cloud-settings` and
  `/v2/blobs/{project}/{hash}`;
- `POST /v2/devices`, `/v2/presence`, `/v2/sync/report` and
  `/v2/governance/action` for `catalog`, `requests`, `request`,
  `installation`, `read-notification` and, with write access, `submit`;
- with write access, `POST /v2/sync/push`, `/v2/sharing/selected`,
  `/v2/sharing/selected/reconcile`, `/v2/sessions/copy`,
  `/v2/sessions/resolve`, `/v2/sessions/reconcile` and
  `/v2/cloud/team-session-blobs`, and `PUT /v2/blobs/{project}/{hash}`;
- with write access, `POST /v2/cloud/private-cloud-settings`, to turn the
  account's Only me capture off or drop kinds, and, with Only me items too, to
  turn it on, add kinds and record that the notice was seen. Without Only me
  items those return 403 with `not_granted`, so a sign-in approved without
  them, or one whose account paused them, can't start capture. No sign-in can
  change `allowMcpRead` (403 with `not_granted`), so none lifts a pause on its
  own use of Only me items;
- with Only me items, `GET /v2/cloud/private-items` and
  `/v2/cloud/private-items/{id}`, and with write access,
  `POST /v2/cloud/private-items`, `/v2/cloud/private-items/projects` and
  `DELETE /v2/cloud/private-items/{id}`;
- `GET` and `DELETE /v2/cli/credential`;
- `POST /v2/blobs/links`, whose [signed links](compatibility.md#signed-blob-links)
  need no credential and keep working for at most 15 minutes and 5 seconds
  after a sign-out, a narrower grant, a revoked connection or thencee sign-in
  turning off;
- with `sessions`, `POST /v2/cli/handoff`, which opens a session as a
  Markdown handoff. See
  [thencee CLI sign-in](compatibility.md#thencee-cli-sign-in).

A project outside the grant returns 403 with `not_granted`, after the usual
`not_member`, `project_archived` and `project_deleted` answers. So do writes
from a read-only sign-in, and saving a team or Only me item of a kind the grant
leaves out. The grant is checked before project rules, so such a save is never
told to submit a suggestion instead. Pulls and Only me lists leave those kinds
out. Updating or deleting an Only me item that is missing, or stored as such a
kind, answers 404 as reading it does, wherever the item is filed, so a sign-in
learns neither that the item exists nor its project. `POST /v2/presence` needs
a grant that reads sessions, and `/v2/sessions/reconcile` and
`/v2/sharing/selected/reconcile` need one that saves them. An expired, revoked
or unknown credential returns 401 with `cli_credential_invalid`.

A sign-in with Only me items reads an item filed in a project outside its grant
with `projectName: null`, but can't change it. An update, whether it names no
project, that project or one in the grant, and a delete each get `not_granted`,
whatever that project's Only me saving setting. This holds while the author can
still open the project. An item whose project was archived or deleted, or that
the author left, is in their personal space, which the sign-in can change.
thencee should leave such an item as it is and tell the user that its project
isn't part of this sign-in, so they can change it in Orka instead.

The connections list in Dashboard and on the self-hosted connections page shows
each connection's sign-ins under `cliLogins`, and a user can sign out any of
them there with `revoke_cli_login`. A sign-in's `lastUsedAt` stays null until
thencee first uses it; the exchange doesn't count. The list's top-level
`cliLoginAvailable` is false while `ORKA_HOSTED_MCP_CLI_LOGIN` is off. Its
sign-ins stay listed and can still be signed out, but thencee can't use them,
and the self-hosted page says so above any sign-ins it lists. Revoking the
connection ends its sign-ins, whether from that list, through
`/hosted-mcp/oauth/revoke` or after refresh-token reuse outside the retry window. When a
connection's own 30 days end, its sign-ins keep their expiry. The list then
marks it `mcpExpired` and keeps it until its last sign-in ends. Cleanup keeps
it while a sign-in lasts or an unused ticket can still be exchanged, and
removes it after that. It removes revoked or expired sign-ins and tickets a
day after they end.

A credential is a bearer token: anyone holding it has its access until it
expires or is revoked. thencee stores it on the machine where it runs, in the
system keychain where available. A ticket is a bearer credential too, for its
10 minutes: whoever exchanges it first signs in. Handoff secret detection flags
both `thencee_cli_` and `thencee_ticket_` values.
