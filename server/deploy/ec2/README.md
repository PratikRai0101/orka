# EC2 deployment

Use a Linux EC2 instance with Docker Engine and Compose v2, a domain pointing to it, and encrypted persistent EBS mounted at `/srv/orka`. Open inbound TCP 80/443 (UDP 443 optional), and restrict SSH to administrators. No database, auth, or blob service ports are public.

For the small Ubuntu 24.04 Graviton deployment, `sudo bash bootstrap.sh vol-<data-volume-id>` mounts the dedicated data volume, installs Docker/Compose, adds 1 GB of swap, and makes Docker require the data mount. It only formats a blank volume whose EBS serial matches the supplied ID; it refuses the operating-system disk and existing unfamiliar data.

From `deploy/ec2`:

```sh
cp .env.example .env
chmod 600 .env
# Generate separate secrets with: openssl rand -hex 32
sudo mkdir -p /srv/orka/postgres /srv/orka/blobs /srv/orka/caddy
sudo chown 1000:1000 /srv/orka/blobs
sudo chmod 700 /srv/orka/blobs
# Edit .env with the real domain and random passwords.
docker compose config --quiet
docker compose pull
docker compose up -d
docker compose ps
```

Passwords embedded in connection URLs must be random hex or properly percent-escaped. The init script creates `orka_api` and `supabase_auth_admin` with separate schemas and passwords. GoTrue runs its own auth migrations; the API runs the idempotent Orka migration. The fresh `orka` schema does not reuse old development `workspace` data.

Use `https://<domain>` as the client's only service URL. Caddy obtains HTTPS certificates. The app supports passwords, GitHub OAuth, and email magic links/codes. Password-only deployment remains the default. Public signup is disabled; provision approved accounts through GoTrue's internal [admin create-user API](https://supabase.com/docs/reference/javascript/auth-admin-createuser), setting a separate strong password and `email_confirm: true`. This provisions access explicitly without sending confirmation mail. Authenticate administrative requests with a short-lived `service_role` JWT signed using the private JWT secret; keep that operation on the server's private Compose network. The exchange proxy does not expose signup or admin routes. Never ship an admin token or JWT secret to a client.

GoTrue handles password hashing, refresh, and rate limiting; the app stores only session tokens in macOS Keychain. The exchange API validates bearer tokens against GoTrue's `/user` endpoint. Project membership is checked separately for every metadata/blob operation. SMTP settings are optional for this password-only setup. Enable magic-link/code login using Resend or SMTP and GitHub OAuth using the [authentication guide](../../docs/authentication.md). That guide also documents the Cloud overlay, in-app service selection, signup policy, and preflight checks. Password recovery and email-change UI are not part of this release. Auth is self-hosted; no Supabase project, inference API, Railway service, or hosted storage bucket is needed.

An Elastic IP can be used before choosing a domain: set `DOMAIN` to that address and `CADDY_CONFIG=Caddyfile.ip`. This configuration explicitly requests Let's Encrypt's `shortlived` profile and supplies a default certificate name for clients that omit SNI for IP addresses. Caddy renews the approximately six-day certificate automatically; keep ports 80/443 reachable and the Caddy data directory persistent. No private CA installation is required. For a domain later, switch back to `CADDY_CONFIG=Caddyfile`, set `DOMAIN`, and recreate auth/Caddy so their public URLs match.

Health checks cover PostgreSQL, GoTrue, API, and Caddy. `/health` verifies database connectivity; Compose separately checks auth health. API operational errors contain method and status without request bodies, file contents, or credentials. Access logging is disabled at the reverse proxy. Review GoTrue error logs and SMTP operations under your deployment's data policy. Keep `.env`, JWT secrets, EBS contents, and backups private.

## Backups and restore

These commands apply to the manual single-API Compose stack. For a managed
installation with two API slots, use the [managed recovery steps](../../docs/continuous-deployment.md#routine-releases-and-recovery).

```sh
sudo ./backup.sh /srv/backups/orka-$(date -u +%Y%m%dT%H%M%SZ)
sudo ./restore-check.sh /srv/backups/<backup>
```

Backup pauses both API and auth writers, dumps the database and roles, compresses blobs into `blobs.tar.gz`, computes checksums, and restarts both writers even after a failure. Compressed output is capped below available disk space, reserving 1 GiB. Expect a maintenance window while the archive is created. Store an encrypted copy off the instance. Back up `.env` and the JWT secret separately in your secret store; a database dump alone cannot restore sign-in credentials/configuration.

The restore check requires Python 3 (installed by bootstrap), uses a disposable database container, restores schema/data, and streams every cataloged blob through SHA-256 and size checks without extracting the archive. Both compressed and older `blobs.tar` backups are supported. The temporary database and its volume are removed afterward; the live database is never targeted. Run this check after backups and before relying on an upgrade. PostgreSQL 17 is pinned for dump/restore compatibility.

For a recovery, close public ingress and stop API/auth before replacing data.
Restore roles (skip the existing `postgres` role), create a fresh `orka` database
with the original role ownership, and restore `database.dump` using
`pg_restore --exit-on-error`. Extract the verified `blobs.tar.gz` (or older
`blobs.tar`), restore the original private `.env`, and fix blob ownership to UID
1000. Apply the eligible release's migrations to the restored database. Start
auth and the eligible API build on private ingress for verification.

Permanent deletion erases the item from live storage immediately. Isolated
archives follow the existing backup cycle and can contain earlier copies. Keep
a restricted erasure record outside the restored archive so it survives a
recovery. Record the project ID, resource ID, and time for `resource.permanently_deleted`
and `resource.purged` audit events that commit after the backup. Use the audit log
from the source service to reconcile this record when it is available.

Reapply every recorded post-backup erasure on the restored service before
reopening access. With an authorized account, obtain the item's revision from
the restored database or API. Pass that revision as `expectedRevision` to
`POST /v2/resources/permanent-delete` with its `projectId` and `resourceId`.
Confirm each erasure succeeds and the restored item is unavailable through
normal reads before marking it reconciled. For an already-absent item, verify
its absence in the restored data. Keep ingress closed until every recorded
erasure is reconciled and health, sign-in, and an authorized project pull pass.
Apply the [traffic eligibility rule](../../docs/continuous-deployment.md#shared-resource-retention-traffic-rule)
to the API serving the recovered data.

## Upgrade

Take and verify a coordinated backup first. Change pinned image versions or digests intentionally, run `docker compose pull`, and restart. Check restart recovery, auth refresh, project isolation, and the physical two-Mac acceptance checklist. Native adapter versions and desktop sidebar behavior are separate release gates from server health.

`docker compose up -d` leaves a running Caddy on its loaded configuration, and its bind mount can keep showing a Caddyfile that `git pull` replaced. Load a changed Caddyfile without a restart by passing it on stdin, naming `Caddyfile.ip` instead if `CADDY_CONFIG` does: `docker compose exec -T caddy caddy reload --config - --adapter caddyfile < Caddyfile`.

When rolling back the manual stack to an API image that predates migration 012,
restore the coordinated pre-upgrade database and blob backup. The older
image's startup requires a migration ledger that ends before 012. For an
installation with two API slots, follow the managed recovery steps above.

Use the following operator command to populate missing emails for dormant
project members from the local GoTrue database when needed. It preserves
existing identity labels and populated emails and logs counts only. The API
role retains no access to the auth schema. Ordinary authenticated requests
keep emails current afterward.

```sh
docker compose exec -T db psql -X -U postgres -d orka -v ON_ERROR_STOP=1 < backfill-member-emails.sql
```

## Hosted MCP for existing projects

New projects have Hosted MCP team access on. Projects created before that
keep their earlier setting. After deploying that API release, copy
`scripts/enable-hosted-mcp-for-existing-projects.sh` from the same release to
the host and run it once. Set `PSQL` to a psql command for the Orka database,
or pass a connection string as the last argument. Set
`ORKA_HOSTED_MCP_PROJECT_IDS` to the API's value, or to an empty value if the
API has none; the script refuses to run without it:

```sh
export PSQL="docker compose exec -T db psql -U postgres -d orka"
export ORKA_HOSTED_MCP_PROJECT_IDS="" # the API's value, if it has one
bash enable-hosted-mcp-for-existing-projects.sh --dry-run
bash enable-hosted-mcp-for-existing-projects.sh
```

Run Compose commands from the stack's directory, or use
`docker exec -i <database container> psql -U postgres -d orka` instead. The dry
run lists the projects it would change and changes nothing. The script turns
access on only for projects that never had a setting, lists their IDs, and
changes nothing when run again. It never overrides an Owner: projects whose
Owner turned access off stay off and are listed, so you can follow up with
them. Projects in `ORKA_HOSTED_MCP_PROJECT_IDS` are already on through that
setting, and the API's value tells the script to leave them alone. Otherwise
their existing connections would need fresh consent.

## Optional Cloud product analytics

Orka Cloud can send explicit desktop, Dashboard, and API events to PostHog.
Leaving `ORKA_POSTHOG_PROJECT_TOKEN` blank disables capture and its capabilities.
Set `ORKA_POSTHOG_DESKTOP_ENABLED=false` to stop PostHog delivery for events
attributed to the desktop app or its local connector. The API still accepts
those clients' valid requests. Dashboard events and service-origin events
continue to use the configured PostHog project.
Set the token in the managed host's private `.env`. Set `ORKA_POSTHOG_REGION`
to the project's region (`us` or `eu`) and generate a separate
`ORKA_POSTHOG_ID_SECRET` with `openssl rand -hex 32`. Preserve that secret
across deployments to keep the same pseudonymous account IDs. Use a separate
project and secret for staging. Run the managed deployment configuration check
before rolling out the API.

The [product event catalogue](../../internal/server/product-events.txt) lists each event, its allowed producers and its ordered, enumerated dimensions. Settings saves include the committed field and bounded values. Connector events carry only an allowlisted tool name and outcome. Foreground views settle for 750 ms. The API timestamps batches in order and counts committed project and revision changes once at the owning transaction. Registration is limited to one per account per UTC day. Connector calls with the same tool and outcome on the same account and service coalesce for five minutes in the connector process.

Each process admits 5,000 milestones and 5,000 usage events per UTC day. Signed-in usage has a shared 180-event account budget, including at most 45 views. Anonymous sign-in and sign-out lifecycle events have random per-event IDs, person processing disabled, and separate limits of 10 per minute and 200 per day. Repeated app launches, background polls, keystrokes, tool arguments, search text, file paths, ENV keys and workspace content are excluded. Delivery is best effort. Restarts and additional replicas have independent budgets.

### Product reports

Run `node scripts/posthog-reports.mjs --plan` to inspect the report definitions. Set `POSTHOG_PROJECT_ID`, `POSTHOG_REGION` and `POSTHOG_PERSONAL_API_KEY` in a private operator environment. The management credential needs dashboard and insight read/write and query read access for this project. The capture token stays on the backend.

Run `node scripts/posthog-reports.mjs --apply` to create or update the managed **Product usage** dashboard and print its URL. Open **User paths across desktop and dashboard** for navigation, or **Successful feature usage by surface** for adoption. The other reports cover onboarding, session retention, Settings, collaboration, reliability and connectors. Paths include historical screen views and recognized action names. Older generic Settings saves cannot recover the fields that changed. Session retention begins with prefix-free captures.

Run `node scripts/posthog-reports.mjs --verify` to read 30 days of stored events. It reports path edges and feature counts by surface and exits with status 2 for empty results. It never issues capture requests. Connectors measure observed tool use after coalescing. Totals describe admitted events and can undercount busy accounts.

PostHog creates a person profile from authenticated events using the account's
stable HMAC pseudonym. The API sends the user's GoTrue-confirmed email as a
person property with accepted signed-in desktop or Dashboard usage. The update
uses an existing event and lets you search by email in **People**. Open the
person to see their timeline across desktop, Dashboard, and API events. Older
events carry the same distinct ID. PostHog applies identified event pricing to
new events linked to a person. The API uses email only in PostHog’s `$set`
profile update. PostHog can expose that instruction on recent events and
include person properties in event snapshots. The change leaves all other
profile and workspace details in Orka. GeoIP enrichment is disabled.
[PostHog People](https://posthog.com/docs/data/persons)
[PostHog event storage](https://posthog.com/blog/changing-event-storage#what-properties-expire-after-60-days)
Disable [IP data capture](https://posthog.com/docs/settings/projects#ip-data-capture-configuration)
in the PostHog project to suppress storage of the API server's egress address.
Self-hosted server builds leave capture and its capabilities disabled.
