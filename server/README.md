# Self-host Orka with Docker Compose

Run your own Orka service from this public source tree. The server needs Docker,
a shell and OpenSSL. Backups and upgrades also need Bash and Python 3. You do **not** need Node.js, Rust, a Supabase project, an
Orka Cloud account, private registry access, or email/OAuth keys for the default setup.

## Operator releases

An operator archive contains only the deployment configuration, one `orka-server`
interface and backup/recovery tools. It has no npm workspace, tests, source tree or
managed AWS/SSH automation. Install Docker Compose **2.24 or later**, a shell and
OpenSSL; backups/recovery also require Bash and Python 3.

Extract a reviewed archive and run the setup commands below directly in its
`orka-server/` directory. Its image is pinned by the release. No Git or source build
is needed. A source checkout can use the same path explicitly:

```sh
sh ./orka-server setup --local --email you@example.com --image registry.example/orka:version
```

Use the image reference from the reviewed release. This change does not assume an
unpublished image is available. Maintainers generate an archive from the selected
image using `npm run package:operator -- registry.example/orka:version` and publish
it with the matching image digest. Image updates use
`sh ./orka-server upgrade --image registry.example/orka:new-version`; the helper
verifies a backup before changing the installed image, then loads that image's
`deploy/ec2/Caddyfile` into the running Caddy and installs it.

It replaces your Caddyfile only if the file is unchanged: a release shipped it,
as the lists of shipped Caddyfiles in the archive and the image say, or upgrade
installed it, as `.runtime/installed-caddyfile.sha256` records. If you changed
the file, for example to add a site, headers or TLS settings, upgrade keeps it,
saves the release's version beside it as `deploy/ec2/Caddyfile.new` and
continues. If Caddy rejects the release's file, upgrade stops, keeps yours and
saves the rejected one as `deploy/ec2/Caddyfile.rejected`. If the image has no
Caddyfile, upgrade says so and leaves yours as it is. It keeps
`deploy/ec2/Caddyfile` current even when `CADDY_CONFIG` names another file.

Upgrade then checks the file Caddy loads for every line of the release's log
filter and lists the lines it lacks. Without them, Caddy can write invite
links, signed blob links, sign-in tokens and keys to its log when it can't
reach the API. Copy what you need from `Caddyfile.new`, or from `Caddyfile` for
a file that `CADDY_CONFIG` names, such as the `log` block at its top. If your
`log` block has an older `request>uri query { … }` filter, remove it: a regexp
added after it silently replaces it, and one added before it stops the file
from loading. Then check your file and load it from the installation directory:

```sh
docker compose exec -T caddy caddy validate --config - --adapter caddyfile < deploy/ec2/Caddyfile
docker compose exec -T caddy caddy reload --config - --adapter caddyfile < deploy/ec2/Caddyfile
```

If the file doesn't load, Caddy keeps its previous configuration.

The helper in an archive from before signed blob links installs no Caddyfile.
Extract the new release's archive over the installation directory first,
leaving out your Caddyfile so the new helper can check it. The archive holds no
`.env` or `.runtime`, so your configuration and data stay:

```sh
tar -xzf orka-server.tar.gz --strip-components=1 --exclude='*/deploy/ec2/Caddyfile' -C /path/to/orka-server
sh ./orka-server upgrade --image registry.example/orka:new-version
```

## Quick start: try it on your computer

Install [Docker Desktop](https://docs.docker.com/desktop/) on macOS, or
[Docker Engine and its Compose plugin](https://docs.docker.com/engine/install/)
on Linux. On Windows, run these commands in WSL2 with Docker integration enabled.
Start Docker before continuing. Install Git and OpenSSL if they are missing.

From a fresh terminal:

```sh
git clone https://github.com/whysosaket/orka.git
cd orka/server
sh ./orka-server setup --local --email you@example.com
sh ./orka-server credentials
```

Replace `you@example.com` with your sign-in email. No email is sent. The first
command builds the server, starts its database/authentication services, creates
your account, checks health, and prints the connection address. The first build
can take several minutes. The credentials command deliberately displays your
saved login in your local terminal so you can copy it into Orka.

On your Mac, download the universal DMG from [Orka releases](https://github.com/whysosaket/orka/releases),
open it and drag Orka into Applications. The installer supports Apple Silicon
and Intel Macs with macOS 12 or later. Open Orka, choose **Connect to your server**, enter
`http://127.0.0.1:8080`, and sign in with that email and the generated password.
Create/connect a project and choose what to share as usual.

Use **Inbox** in the desktop app to send an Only me message or leave a
handoff for the members of a team project. Both destinations are stored on this
server. Open a message and reply to continue its conversation with the same
people. The desktop connector can use the inbox when you approve its inbox
permission. Sending, replying, and changing a handoff also require Write access.

Shared sessions can come from Codex, Claude Code, Pi, OpenCode and Antigravity.
The desktop uploads Pi, OpenCode and Antigravity snapshots only to a server that
advertises them. An older installation leaves those shares queued on the Mac
until you [upgrade](#back-up-and-upgrade) it.

Local mode is available only on this computer. To use the server from other Macs,
follow the public HTTPS setup below. If port 8080 is busy, use:

```sh
sh ./orka-server setup --local --port 8181 --email you@example.com
```

The helper prints the new address and updates your saved connection details.
Re-running setup preserves the database, account password and server secrets.
Running `sh ./orka-server setup` without flags also offers guided setup in a terminal.

## Run a server for your team

Use a Linux server you administer with Docker Engine, Compose, Git and OpenSSL.
Point a domain's DNS records at that host and allow inbound TCP 80 and 443.
If you publish an AAAA record, IPv6 must reach the same host. Keep database/auth
ports private. No Node.js or npm installation is needed.

```sh
git clone https://github.com/whysosaket/orka.git
cd orka/server
sh ./orka-server setup --domain sync.example.com --email you@example.com
sh ./orka-server credentials
```

Replace `sync.example.com` with your real hostname. The helper starts Caddy,
waits for service health, and checks public HTTPS. In the desktop app, choose
**Connect to your server**, enter `https://sync.example.com`, and sign in.

The server runs PostgreSQL, GoTrue, the Orka API and Caddy through Docker Compose.
Only Caddy publishes ports in public mode. Caddy obtains and renews TLS
certificates. Named volumes persist the database, blobs and certificates.

Each new installation gets its own saved Compose project name and image tag.
Reuse its directory and private `.env` when restarting or upgrading. Do not run
setup in a new checkout to upgrade an existing server. Existing bind-mounted
deployments keep their original configuration until explicitly migrated.

## Everyday commands

Run from `orka/server`; the helper remembers the mode, project name and port:

```sh
sh ./orka-server status
sh ./orka-server doctor
sh ./orka-server logs
sh ./orka-server stop
sh ./orka-server start
```

Stopping removes containers and keeps your data. Starting reuses installed images and restores the saved installation without a build. To add a teammate:

```sh
sh ./orka-server user teammate@example.com
```

This writes that user's generated login to the private file named in the output.
Read it locally and deliver it through your usual secure channel. Then invite
the account to a project from Orka. Your teammate can open the invite link in a
browser and join there with that login, or join in the Orka app. Server accounts
and project membership are separate; public registration is disabled by default.

Your owner login is saved in `.runtime/accounts/owner.json` with mode 0600.
Store the password securely. You can remove the local login file after saving it;
the account continues to work. If removed, use `start` for ordinary restarts.
Setup will never reset an existing account's password to replace a missing file.

## Back up and upgrade

```sh
sh ./orka-server backup
```

This briefly pauses writers, backs up the database, roles, blobs and private
server configuration, restarts the services, and verifies an isolated restore.
It prints the private backup directory. Keep encrypted off-host copies:
**these backups include server credentials**. An optional path chooses the destination:

```sh
sh ./orka-server backup /absolute/private/backups/orka
sh ./orka-server verify-backup /absolute/private/backups/orka
```

To upgrade, keep this installation's directory, `.env` and named volumes. Read
[compatibility](docs/compatibility.md) and any [data migration requirements](docs/project-sources.md),
then select the new reviewed source revision:

```sh
git pull --ff-only
sh ./orka-server upgrade
```

Upgrade takes and verifies a backup before rebuilding/restarting. A failed backup
blocks the upgrade. It does not fetch source or rotate credentials automatically.
In public mode, it then loads the new `deploy/ec2/Caddyfile` into the running
Caddy, which keeps serving without a restart. If the file doesn't load, Caddy
keeps its previous configuration and upgrade stops with the error. `start`
leaves a running Caddy as it is. Check sign-in and sync afterwards. An image
rollback alone cannot reverse a destructive database migration.

### Move an existing migration ledger to the baseline

Fresh installations use `001_initial.sql` and subsequent incremental migrations
and need no reset.
For an existing server that completed all eleven historical Orka migrations:

```sh
sh ./orka-server upgrade --reset-ledger
```

This takes and verifies a backup, replaces only the completed Orka migration
ledger with its baseline entry, applies subsequent incremental migrations, and
restarts. It preserves accounts, projects,
resources and blobs. Incomplete or unknown histories are rejected unchanged.
GoTrue's separate authentication migrations are unaffected. See
[baseline compatibility](docs/compatibility.md#initial-schema-baseline).
After adoption, keep using baseline-based images. Restoring the pre-upgrade backup
is required to return to an historical server version.

## Recover onto a clean host

Use a fresh Docker host with no existing Orka volumes for this installation.
Clone the source revision recorded in the backup's `source-revision.txt` and
verify the backup first. `source-manifest.json` also records the server snapshot;
a backup of an uncommitted candidate needs that candidate's source files.
Run recovery in the fresh release/source directory:

```sh
sh ./orka-server restore /absolute/private/backups/orka
```

The command verifies the archive and database restore, restores the original private
configuration, and refuses to reuse existing containers or volumes. It requires
no existing `.env`. For a recovery drill on the same Docker host, choose a fresh
`--project orka-recovery`; local backups also accept `--port 8181`. Never restore
over a live installation. Bind-mounted legacy installations retain their separate
migration procedure.

Keep the original database passwords and JWT secret from the backup. If the
operator's numeric UID/GID changed, update `ORKA_OPERATOR_UID/GID` in `.env`
to match `id -u` and `id -g` before provisioning more accounts. Point the
original domain at the new host and verify sign-in/project sync before reopening
access. Original account passwords still work; saved plaintext login files are
not required for recovery. Never restore these commands over a live installation.

## Sign-in and optional configuration

Self-hosted Orka uses email and password sign-in directly through the API.
Provision accounts with `sh ./orka-server user you@example.com` and share
each private credential file with its intended user. Public signup is disabled.
If an existing user previously signed in with GitHub or email links, set a
password on their existing GoTrue account before upgrading. Preserving its user
ID preserves project memberships. See [authentication](docs/authentication.md)
for the operator procedure.

Optional [GitHub repository connections](docs/github-repositories.md) remain
available for password accounts. Edit the private `.env` and run
`sh ./orka-server start` to apply settings.

Optional project invitation email uses the same file: set `SMTP_HOST` and
`SMTP_FROM`, plus `SMTP_USER` and `SMTP_PASSWORD` if the relay needs a login.
See [email delivery](docs/email-delivery.md) for the settings, the sending domain
and the DNS records that mail providers check.

No inference provider is required for sharing instructions, skills, plans,
sessions or ordinary memory additions/deletions. Memory replacements and
conflicting edits remain queued until optional JEV is enabled and configured;
disabling JEV does not silently discard conflicts.
See [memory consolidation](docs/memory-consolidation.md).

Desktops share plans from Pi, OpenCode and Antigravity only after you set
`ORKA_ASSISTANT_PLANS=true` in `.env` and run `sh ./orka-server start`. Leave it
`false` until everyone in your projects runs a desktop that can read these
plans: desktop 0.3.35 and earlier report a sync error for each one. See
[compatibility](docs/compatibility.md#memory-attribution-and-plans-from-pi-opencode-and-antigravity).

Team sessions are shared as readable transcripts, without tool calls unless a
person's account includes them. To share native sessions instead, set
`ORKA_TEAM_COMPACT_SESSIONS=false` in `.env` (`0`, `off` and `no`, in any case,
work too) and run `sh ./orka-server start`. Desktop 0.3.27 and earlier can't
share sessions with the team while readable sessions are on. If anyone in your
projects still runs one, set `false` before you upgrade, and remove it once
everyone has updated. Turning it off after the upgrade also works, but sessions
already shared as readable transcripts can't be updated until it's on again.
In reviewed projects, decide pending session suggestions before changing the
setting either way, which includes upgrading without setting `false`: a
session suggested before the change can only be rejected after it. See
[compatibility](docs/compatibility.md#compact-team-sessions-by-default).

The API signs 15-minute blob download links with `ORKA_BLOB_LINK_KEY`. Left
blank, each API process makes a random key when it starts, so a restart ends
the links already handed out. If more than one API process serves your domain,
for example behind a load balancer, set the same key on each, made with
`openssl rand -hex 32`. Otherwise a link signed by one process fails at
another. Behind a load balancer or proxy of your own in front of Caddy, every
client counts as that proxy's address, so all of them share the per-address
limits on asking for links and on refused links. The API and the bundled Caddy
keep a link's query out of their logs. A load balancer or proxy of your own
logs separately, so keep query strings out of its logs too. See
[compatibility](docs/compatibility.md#signed-blob-links).

## Troubleshooting

- **Docker unavailable:** start Docker Desktop, or check the Docker daemon and
  your Docker Engine permissions, then repeat the same setup command.
- **Port already in use:** repeat local setup with `--port 8181`. Public servers
  need ports 80/443 available for Caddy.
- **Public HTTPS check failed:** check A/AAAA records, firewall/router rules and
  `sh ./orka-server logs caddy`. After correcting them, run
  `sh ./orka-server doctor`; keep the existing `.env`.
- **Cannot sign in:** run `doctor`, use the exact printed service address, and
  retrieve the owner login with `credentials`. For a teammate, use their
  account file. Provisioning an account does not automatically join a project.
- **Setup interrupted:** run the same setup command again. Configuration,
  passwords and volumes are preserved. An uncertain account-creation response
  retains its credential file for recovery.
- **Data seems missing:** use the original directory and saved
  `COMPOSE_PROJECT_NAME`. Starting another project creates different volumes.
  `docker compose down --volumes` permanently deletes that project's volumes.

## Source updates

The canonical backend owns the server schema and implementation. For public
exports, apply the GPLv3 licensing commit to the selected backend revision.
Export the reviewed commit into the public repository with:

```sh
node scripts/export-public-server.mjs <public-checkout>/server
```

The exporter records the committed source revision and per-file hashes, excludes
private configuration/history, and refuses to overwrite local source edits.
Use `--candidate` only for explicit local validation of uncommitted work. Public
users build entirely from the checked-in snapshot; no private access is needed.
Implementation plans are local notes and are not included in source releases.

The export also leaves out Orka Cloud's staff details. A managed build compiled
from the public source therefore has no Dashboard owner and sends no welcome
email. A self-hosted server has no Dashboard and never sends the welcome email.

## Direct Compose and development

The helper is a small shell wrapper over the checked-in Compose files. Generated
`.env` saves `COMPOSE_FILE` and `COMPOSE_PROJECT_NAME`, so direct commands work too:

```sh
docker compose ps
docker compose logs --tail 100 api
```

For source development, `sh ./orka-server build` builds the image without starting services.
The helper builds during setup/upgrade; ordinary `start` uses the installed image.

Contributors need Go 1.27.5, Node.js 24+ and PostgreSQL binaries for integration tests.
The server has its own dependency graph:

```sh
npm ci
npm run build
npm run test:go
npm run contracts:check
npm run typecheck
npm run lint
npm run format:check
npm test
npm run test:integration
npm run licenses:check
npm run test:self-hosted
```

The README test uses only an isolated public snapshot. It executes setup,
repeated setup, account provisioning, real governed sharing, cold restart,
backup/upgrade and full recovery into new volumes. Other final-image tests cover
real GoTrue/PKCE and captured SMTP/Resend. They do not establish real email/OAuth
delivery, public DNS/TLS for your domain, or signed macOS/two-Mac handoff.

`source-manifest.json` records the canonical backend commit, candidate status
and per-file hashes. Public builds need no access to that repository.
The server is licensed under the [GNU GPL version 3 only](LICENSE). Preserve the
[license notices](THIRD_PARTY_NOTICES.md) and
[dependency inventory](docs/dependency-licenses.md). When distributing server
images, make the complete corresponding source for that build available.

## Contributor layout

Native server source lives in `internal/server/` and the single executable entry
point in `cmd/orka-server/`. The unchanged SQL baseline stays in
`packages/server-core/migrations/`; shared desktop contracts stay in
`packages/protocol/`. Generated contracts are embedded in Go and checked for drift.

`tests/acceptance/` runs Docker and operator drills. PostgreSQL integration tests
call Go through a test-only bridge. `tests/fixtures/` provides synthetic data and
native-client fixtures. Server unit tests run directly against the Go implementation.
`scripts/managed/` and `scripts/release/` are maintainer tools.

Production images contain a native Go executable and no Node/npm runtime. The
same HTTP contracts, hashes, database schema, blob storage and operator commands
are preserved. Upgrading a current baseline requires no database conversion.
Preserve [Go dependency notices](GO_THIRD_PARTY_NOTICES.md) when distributing it.

Optional [GitHub repository connections](docs/github-repositories.md) let members
clone authorized repositories from Orka and request missing access. They use the
same GitHub App as sign-in, with separate user and repository consent.

## Optional Hosted MCP for cloud agents

Hosted MCP is disabled by default on self-hosted servers (`ORKA_HOSTED_MCP_ENABLED=false`).
To let cloud agents such as Grok Bot connect over Streamable HTTP and OAuth 2.1
without a managed Dashboard, configure a public HTTPS domain (`PUBLIC_URL`) and set:

```sh
ORKA_HOSTED_MCP_ENABLED=true
ORKA_HOSTED_MCP_REDIRECT_URIS=https://www.cursor.com/agents/mcp/oauth/callback,https://grok.com/connectors-oauth-exchange-code/
# Optional: pre-enable specific team project UUIDs
# ORKA_HOSTED_MCP_PROJECT_IDS=
# Optional: let connections sign in the thencee CLI
# ORKA_HOSTED_MCP_CLI_LOGIN=false
# Optional: the published thencee package that the sync and sign-in commands run
# ORKA_THENCEE_PACKAGE=
# Optional: answer clients that speak MCP revision 2026-07-28, with team skills
# ORKA_HOSTED_MCP_SKILLS_EXTENSION=false
```

When enabled in self-hosted mode, `/hosted-mcp/oauth/authorize` redirects to the
server's built-in consent page at `/hosted-mcp/consent`, where users sign in with
their server email and password to review access before approving the connection.
Orka preselects eligible destinations and permissions, including each user's
Only me items and session conversations. An agent with Only me items reads the
user's Only me items from all their projects, not only the selected ones, and
lists them beside the team's items, marked as visible only to that user. Nobody
else reads them, including project owners. To share saved session tool calls
and results, enable them under
**Advanced permissions**. Use the same controls to limit access or choose up to
100 team projects when more are available. New OAuth requests that omit
`scope` or send an empty value ask for read and write access. The consent page preselects Inbox
management when writes are requested and an eligible destination is available.
Clients can request `orka.read` to connect with read access. New projects
have team access on, and project owners can turn it off or back on at
`/hosted-mcp/connections`.
Disabling a project removes it from existing grants. Re-enabling it requires
fresh consent. Users can review and revoke their own connections on the same
page, or revoke directly via `/hosted-mcp/oauth/revoke`. **Choose projects**
there changes a connection's team projects, for example after joining a
project. Saving is fresh consent to each chosen project.

Projects created before team access was on by default keep their setting. To
turn it on for those that never had one, run the
[one-time script](deploy/ec2/README.md#hosted-mcp-for-existing-projects) from
the server directory after upgrading. Set `ORKA_HOSTED_MCP_PROJECT_IDS` to its
value in `.env`, or to an empty value if `.env` doesn't set it. The script
refuses to run without it:

```sh
export PSQL="docker compose exec -T db psql -U postgres -d orka"
export ORKA_HOSTED_MCP_PROJECT_IDS="" # the value in .env, if it sets one
scripts/enable-hosted-mcp-for-existing-projects.sh --dry-run
scripts/enable-hosted-mcp-for-existing-projects.sh
```

Set `ORKA_HOSTED_MCP_CLI_LOGIN=true` to let connections sign in the thencee
CLI. The consent page then offers "Sign in the thencee CLI" and, for clients
that request writes, "Save changes from the thencee CLI". Neither is
preselected. The connection's `create_cli_login` tool gives the user a
single-use command, and thencee keeps a credential that lasts 30 days with the
connection's access. Users see each sign-in under its connection at
`/hosted-mcp/connections` and can sign it out there. Revoking the connection
ends its sign-ins. See
[thencee CLI sign-in](docs/authentication.md#thencee-cli-sign-in).

The `sync` tool asks the user's running Orka apps to sync. With CLI sign-in on,
set `ORKA_THENCEE_PACKAGE` to the published thencee npm package and version
range, such as `thencee@^0.2`, and the tool also returns a thencee command that
syncs the assistant's own machine. The `create_cli_login` command then runs the
same package. While it is unset, `sync` returns no command and the sign-in
command runs `npx thencee`. Move the range only after the matching version is
published.

Set `ORKA_HOSTED_MCP_SKILLS_EXTENSION=true` to also answer clients that speak
MCP revision 2026-07-28, and serve them team skills through the MCP Skills
extension. Clients that start with `initialize` work as before. See
[MCP revision 2026-07-28](docs/authentication.md#mcp-revision-2026-07-28).
