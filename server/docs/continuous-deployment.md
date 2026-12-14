# Managed backend deployment

The release workflow publishes both architectures of both images and the client packages, then calls **Deploy managed backend** when the repository variable `BACKEND_DEPLOY_ENABLED` is `true`. The same deployment can be run manually from Actions on `main`, selecting a published stable release tag. This direct workflow call also works for releases published with `GITHUB_TOKEN`.

The **Backend checks** triggers for pull requests, merges to `main`, and manual runs are commented out to reduce GitHub Actions runner costs. The release workflow also skips this suite. The [local checks](../README.md#checks-and-releases) are still available. The separate **Security checks** workflow runs weekly and can be started manually.

Production deploys the managed image by digest from that release's `orka-api-image.json`. The tag, package version, release manifest and image revision must identify the same commit on `main`. Compose files come from that exact commit. The workflow never deploys a PR image or a mutable `latest` tag. Both images are built from the same core. Self-hosted operators control their own upgrades. This infrastructure change does not require a desktop package update.

## One-time host setup

Use the existing [EC2 bootstrap and storage setup](../deploy/ec2/README.md) with Ubuntu 24.04, Docker Engine, Compose v2.24.4 or newer, and persistent EBS mounted at `/srv/orka`. Allow HTTPS and SSH from the deployment runner. GitHub-hosted runner addresses vary; use a runner with fixed egress if the SSH security group is restricted by source IP. CI requires the data mount to be present. Provisioning EC2, DNS/TLS, OAuth and Resend is separate from installing the workflow.

Create a dedicated SSH deployment account with Docker access. Docker access is equivalent to root access on the host. On the server, replace `deploy-user` with that account:

```sh
sudo install -d -m 700 -o deploy-user -g deploy-user /opt/orka-api
sudo usermod -aG docker deploy-user
```

Install its public key in that account's `authorized_keys`, with the `restrict` option (no agent/port/X11 forwarding or PTY). Allow normal commands/SFTP for the deployment. Reconnect after adding the Docker group. Create `/opt/orka-api/.env`, owned by that account, with mode `600`, using [the EC2 example](../deploy/ec2/.env.example) and [managed auth settings](authentication.md). Set `DOMAIN=api.tryorka.ai` and `DATA_ROOT=/srv/orka`. Leave Compose project/file selection to CI; it overrides `ORKA_IMAGE` with the digest. Database and blob directories and UID 1000 blob ownership are prepared by bootstrap.

The CI stack is named `orka-managed`. A new installation requires an empty PostgreSQL directory and no existing containers with that project name. An existing CI installation has a one-time Caddy replacement to mount the persistent routing directory. Schedule that step in a maintenance window. Manual stacks under other project names require an operator-managed migration of their Compose state and data.

## Compact team session uploads

Compact team sessions are on unless the deployment's `.env` sets
`ORKA_TEAM_COMPACT_SESSIONS` to `false`, `0`, `off` or `no`, in any case; any
other value, or none, means on, as in the API. A compatible Mac uses the
compact format after detecting the capability. While they are on, every
deployment checks `/v2/instance` for `teamCompactSessions` after cutover. To
turn them off, run **Deploy managed backend** with the current published
backend release and set **team_compact_sessions** to `disable`; `enable` turns
them back on. While they are off, a session shared as a readable transcript
can't be updated. In reviewed projects, decide pending session suggestions
before changing the setting either way: a session suggested before the change
can only be rejected after it. See
[compatibility](compatibility.md#compact-team-sessions-by-default). The
workflow reuses the selected image and saves the setting only after the public
check passes. Deployments default to `unchanged`.

## thencee CLI sign-in

After the Dashboard that lists CLI sign-ins is live, run **Deploy managed
backend** with the current published backend release and set
**hosted_mcp_cli_login** to `enable`. Hosted MCP must already be on. To offer
the released npm package in sign-in and sync commands, set **thencee_version**
to its exact stable version. The workflow checks that both `thencee` and
`@thencee/full` are available on the public npm registry and confirms that
the API advertises the requested package before saving the setting. The
workflow checks `/v2/instance` for `cliLogin` after cutover and saves the
setting only after the public check passes. Run it with `disable` to stop every
CLI sign-in at once. Disabling Hosted MCP turns it off too. Deployments default
to `unchanged`. See [thencee CLI sign-in](authentication.md#thencee-cli-sign-in).

## MCP revision 2026-07-28

Run **Deploy managed backend** with the current published backend release and
set **hosted_mcp_skills_extension** to `enable` to answer clients that speak
MCP revision 2026-07-28 and serve them team skills. Hosted MCP must already be
on. The setting isn't advertised, so the workflow can't check it publicly;
`check-deployment` validates it before the candidate starts. Run it with
`disable` to return to the `initialize`-based versions only, without skills.
Disabling Hosted MCP turns it off too. Deployments default to `unchanged`. See
[MCP revision 2026-07-28](authentication.md#mcp-revision-2026-07-28).

## Plans from Pi, OpenCode and Antigravity

After a desktop build that reads these plans is public, set
`ORKA_ASSISTANT_PLANS=true` in the server's private `.env` and run **Deploy
managed backend** with the current published backend release. The new API
container reads the setting from `.env`; the workflow has no input for it.
Signed-in desktops then see `assistantPlans: 1` in `/v2/projects/capabilities`.
To stop desktops from sharing new plans, set it to `false` and deploy again.
Plans that are already stored stay. See
[compatibility](compatibility.md#memory-attribution-and-plans-from-pi-opencode-and-antigravity).

## Signed blob links

Orka Cloud offers signed blob links only with a key. Make one with
`openssl rand -hex 32`, set it as `ORKA_BLOB_LINK_KEY` in the server's private
`.env`, and run **Deploy managed backend** with the current published backend
release. The deployment check rejects a key that isn't hex or is shorter than
32 bytes before anything changes. Blue and green read the same `.env`, so links
keep working across the cutover. `/v2/instance` then advertises `blobLinks: 1`.
Without the key, the API logs `blob_links_disabled` at startup and the link
routes return 404. Changing or removing the key ends the links already handed
out, which last at most 15 minutes and 5 seconds. See
[compatibility](compatibility.md#signed-blob-links).

## GitHub configuration

Create the `production` environment in `whysosaket/orka-api`. Allow deployment from branch `main` and tags `v*`. Configure these **environment secrets**:

| Secret | Value |
| --- | --- |
| `DEPLOY_SSH_HOST` | Server IPv4 address or hostname reachable on port 22 |
| `DEPLOY_SSH_USER` | Dedicated deployment account |
| `DEPLOY_SSH_KEY` | Complete private SSH key for that account |
| `DEPLOY_KNOWN_HOSTS` | Verified OpenSSH known-hosts entry for that exact hostname/IP |

Verify the host key fingerprint through the EC2 console or another trusted channel before saving its known-hosts entry. The workflow requires strict host-key verification and does not trust a new key discovered during deployment. Store key values in GitHub secrets, not in source control or workflow inputs.

The workflow's short-lived `GITHUB_TOKEN` needs `contents: read` and `packages: read`, including access to the repository's private `orka-api` GHCR package. Images published by this repository's release job inherit its package access; check the package's Actions access if it was created elsewhere. The token is sent over SSH on stdin and is used in a temporary Docker configuration removed on exit. The host does not need a long-lived GitHub token or a source checkout. Application/database/OAuth/Resend secrets stay in the server's private `.env`.

### Temporary EC2 SSH access

For GitHub-hosted runners, configure these optional **production environment variables** together:

| Variable | Value |
| --- | --- |
| `DEPLOY_AWS_ROLE_ARN` | IAM role trusted by this repository's production workflow |
| `DEPLOY_AWS_REGION` | Region containing the instance's security group |
| `DEPLOY_SECURITY_GROUP_ID` | That security group's ID |

The workflow assumes the role using GitHub OIDC, opens TCP 22 only to the runner's public IPv4 `/32`, and removes its uniquely named rule in an `always()` cleanup step, including after deployment failure. Existing administrator rules are preserved. No AWS access keys belong in GitHub secrets. Without these variables, provide SSH reachability through the deployment runner's existing network configuration.

Trust only audience `sts.amazonaws.com` and this repository's exact `production` environment subject. Read `gh api repos/OWNER/REPO/actions/oidc/customization/sub` first: newer repositories use immutable owner/repository IDs in the subject prefix. Append `:environment:production` to the returned prefix. Retain the environment's `main`/`v*` deployment restrictions. Allow `ec2:AuthorizeSecurityGroupIngress` and `ec2:RevokeSecurityGroupIngress` only on the specific security-group ARN, plus `ec2:DescribeSecurityGroupRules` for cleanup. The reusable workflow caller must grant `id-token: write` as well.

A forcibly terminated runner or expired AWS session can prevent cleanup. Inspect rules with description `orka-api-ci-RUN_ID-ATTEMPT` and remove a stranded rule only after confirming that run has ended. A cleanup API failure fails the workflow rather than reporting success.

## First blue-green release

Publish a stable release that includes the managed rollout overlay. On an
existing CI installation, run **Deploy managed backend** manually on `main`
with the initialization input during the maintenance window. The workflow starts
and checks the candidate first. It then replaces Caddy once and initially routes
to the legacy API before attempting the switch. An unsuccessful switch returns
traffic to that API. A new empty host initializes its ingress automatically.

```sh
gh workflow run deploy.yml --repo quaylabshq/orka-api --ref main -f release=vX.Y.Z -f initialize=true
```

Verify GitHub sign-in, magic-link delivery, a token refresh, and desktop project
sync with a blob upload before enabling automatic deployment through
`BACKEND_DEPLOY_ENABLED=true`. Use a staging stack with its own credentials
and run the checks continuously through a successful release, a failed candidate,
and a rollback. The staging acceptance target is zero request errors or
timeouts and zero lost acknowledged writes.

## Routine releases and recovery

GitHub serializes deployments and a host lock excludes overlapping changes.
The host pulls and validates the pinned image, runs a one-shot migration, and
starts the idle API slot on the existing Compose network. Both slots use the
same PostgreSQL database, GoTrue service, and blob directory. Caddy switches
only after GoTrue is healthy and the candidate passes its database health
and managed auth capability checks.
The deploy then checks public HTTPS health, managed auth capabilities and
Dashboard reachability when configured. A failed public check restores the
previous route. Apply the [shared resource retention traffic rule](#shared-resource-retention-traffic-rule)
when choosing that route. The previous slot remains available after a successful
switch and is shut down gracefully before its next reuse.

The workflow skips database and blob backups, restore checks, and backup
pruning. Routing back to an older image leaves committed database changes in
place. If you need to restore an existing archive, schedule maintenance and
stop Caddy, GoTrue, and both API slot containers explicitly before restoring
shared data. Use the database and blob restoration steps from the
[EC2 runbook](../deploy/ec2/README.md#backups-and-restore). Verify that the API
slot in the saved Caddyfile is eligible, start GoTrue and that API privately,
and reapply erasures recorded after the backup before reopening Caddy.
The EC2 runbook's single `api` service commands apply to its manual Compose stack.

API migrations must support both the outgoing and incoming API. Add schema first,
backfill in bounded batches, and remove old fields in a later release after the
rollback window. The API checks its required schema at startup. Rolling back by
redeploying an older tag requires a blue-green-capable release and compatibility
with all schema changes applied since that tag. PostgreSQL, GoTrue, Caddy and
collector image or configuration changes need a separate operation on this
single-host topology.

A skill update can retain links to sources derived from an earlier revision
of the same skill. Once such an update is shared, keep an API version that
supports these links. Older APIs hide the skill and resources that rely on it
from non-owners until a compatible API is restored.

Both API slots can process the durable desktop publication queue. A route
rollback leaves the other slot running. If recovery requires suspending
publication, stop the slot running the publication worker or recreate it
without `ORKA_DESKTOP_UPDATE_ACTIONS_TOKEN`. Check GitHub Actions for any
publication workflow already dispatched.

Release directories in `/opt/orka-api/releases` retain the image digest and
Compose files. Before pruning a release directory, check whether any deployed
container still has a bind mount from that directory. `active` identifies the
attempted release and `current` is updated after verification. The upstream on the first line of
`/opt/orka-api/routes/Caddyfile` identifies the saved API route. Caddy reads
this file on restart. A subsequent deployment reconciles the running proxy
with that file before recycling a slot.

```sh
export COMPOSE_PROJECT_NAME=orka-managed
export COMPOSE_ENV_FILES=/opt/orka-api/.env
export ORKA_ROUTES_DIR=/opt/orka-api/routes
export COMPOSE_FILE=/opt/orka-api/active/deploy/ec2/compose.yml:/opt/orka-api/active/deploy/cloud/compose.yml:/opt/orka-api/active/deploy/cloud/rollout.yml
export ORKA_IMAGE=$(cat /opt/orka-api/active/image)
docker compose ps
docker ps -a --filter label=com.docker.compose.project=orka-managed
```

The lifecycle test covers initial provisioning, legacy ingress setup, successive
releases, failure before cutover, public verification rollback, and interrupted
cutover recovery. The managed image suite exercises the real Caddy hot reload
with authenticated API traffic on a disposable stack.

### Shared resource retention traffic rule

Once shared-resource retention starts, route API and Hosted MCP traffic only
to retention-aware builds, including on rollback. Schema compatibility and
`/health` establish that a build can start against the database. Verify traffic
eligibility separately. Use the pinned build digest and an authenticated
`GET /v2/projects/capabilities` against the candidate API directly. An eligible
build returns a positive `resourceRestoreWindowDays`. Check the saved fallback
route as well. If a standalone Hosted MCP gateway is enabled, verify its
image digest and the API it uses against the eligible release.

The deployment workflow can restore the previous route automatically after a
failed verification. Use maintenance ingress for the first retention-aware
cutover so only release verification can reach the service while the previous
slot uses a pre-retention build. Reopen client traffic after the candidate
passes verification and any route that can regain traffic, including the saved
fallback, points to an eligible build. Apply the same check before subsequent
deploys and rollbacks. Use maintenance mode if there is no eligible fallback.

For the first cutover on existing blue-green ingress, set `retention_cutover`
in **Deploy managed backend** during the maintenance window. The workflow
verifies the candidate release and configuration before replacing the saved
route with maintenance responses. It stops the old slots before migrating the
database and creates a signed blob key if the host has none. A failed cutover
keeps maintenance active. Resume it with the same input and a verified
retention-aware release. The `initialize` input is for legacy ingress adoption.

Set `backfill_hosted_mcp` to run the one-time existing-project script after the
release passes its public checks. The workflow previews the change, then
applies it using the active candidate's project allowlist. Owner opt-outs and
projects already enabled through that allowlist are preserved.

## Vercel dashboard

The managed API host needs `DASHBOARD_URL` (a separate unquoted HTTPS origin)
and `DASHBOARD_PROXY_SECRET` in its protected environment. Its existing cloud
Compose file configures the callback and return allowlist in GoTrue. The
private dashboard deploys to Vercel from Git, with the same proxy secret and its
own persistent cookie key. The API host keeps the existing Compose project,
image and data volumes. Deployment verification checks the public dashboard
health endpoint and advertised origin. Release compatible API changes first.
Test the Dashboard candidate on the stable staging origin, then promote the
Vercel production build. Keep the browser session cookie key and OAuth callback
URLs stable and retain the previous Vercel deployment for rollback. Follow the
private Dashboard repository's rollout instructions for Vercel environment
variables, DNS, provider registration, and smoke tests.

## Managed health and Slack alerts

The cloud Compose overlay starts an independent `health-monitor` service from
the pinned managed image. It samples twice a minute, with no public port or
Docker socket. The Health view in the Dashboard uses the existing Dashboard
bridge and the same verified administrator account as Releases. The
self-hosted Compose and OSS executable have no collector or metrics listener.

- **Services** reports the running endpoints Compose DNS sees and how many pass
  each probe against the one expected endpoint per service. The API probe follows
  the selected slot through Caddy's private listener. GoTrue and the monitor use
  HTTP health checks. PostgreSQL and Caddy use TCP checks. The public API probe
  checks the HTTPS path through Caddy. Dashboard reachability uses `/livez`
  with a five-second deadline. The Dashboard API bridge uses `/health` with a
  ten-second deadline, allowing for the Dashboard's eight-second API request
  timeout. The hosted Dashboard does not have a Compose replica count.
- **EC2 capacity** uses available filesystem blocks for the root and
  `DATA_ROOT` volumes, plus Linux memory, one-minute load, CPU utilization
  between samples and Linux task counts. The cloud
  overlay mounts a root-filesystem file and an empty `DATA_ROOT/health-stat`
  directory read-only for the two capacity measurements. Keep that directory
  empty and on the same volume as the database and blobs.
- **API traffic** uses completed one-minute buckets over the last hour. It
  includes response counts, 4xx/5xx, estimated p50/p95/p99 durations, and average
  and maximum durations for windows with complete timing samples. Recent 5xx events
  contain a timestamp, status, duration, and a route label from a fixed set of paths
  and templates. Missing minutes
  remain gaps. Errors count responses returned by the API, including the
  GoTrue proxy. Public reachability through the ingress is measured separately.
  The collector and API use a key derived from `DASHBOARD_PROXY_SECRET` for
  private scraping. Without that secret, traffic and API error-rate alerts
  are unavailable, while service and capacity checks still run.
- **Alerts** cover degraded services, low root/EBS free space, CPU usage, API
  latency, and API 5xx rate. Edit thresholds, severity, destinations, messages,
  and mentions for individual rules in the Dashboard. The optional diagnostic
  context uses numeric measurements and structured request failure events.
  The monitor persists settings, recent samples and alert delivery state in
  the managed `health-state` volume. Preserve that volume across replacements.
  Checks fire after three consecutive failures and the error rate uses five
  complete minutes and at least 20 requests. The latency rule uses the same
  traffic window. A timing bucket that spans the threshold leaves the alert
  in its current state unless exact duration aggregates resolve the comparison.
  CPU and latency rules are disabled until a Health manager enables them.

The Dashboard liveness and API readiness checks send distinct alerts. The
collector raises a new API readiness alert only when the liveness check passes.
Failed public probes log `health_probe_failed` in the collector's container logs
with the probe ID, elapsed milliseconds, error category and HTTP status (zero
when no response was received). The log omits the request URL and response body.

To enable notifications, create a Slack incoming webhook for the desired
channel and set its URL as `ORKA_HEALTH_SLACK_WEBHOOK` in the protected managed
host environment. Set `ORKA_HEALTH_SLACK_WARNING_WEBHOOK` and
`ORKA_HEALTH_SLACK_CRITICAL_WEBHOOK` for optional additional channel destinations.
Each webhook posts to the channel chosen in Slack. The Dashboard offers the
configured destinations and accepts Slack IDs for mentions and channel links.
The Dashboard shows delivery state without returning the credential. A firing
incident is sent once when delivery succeeds, with a recovery message when it
clears. Unsuccessful delivery retries while the transition remains pending.

Verify the Dashboard deployment serves `/livez` before updating the collector
to a version that uses it. If rolling back to a Dashboard without `/livez`, roll
back the collector first.

Routine API deployments retain the existing collector. After deploying a
release that changes the collector, or after editing its protected webhook
configuration, recreate the collector from the verified current release. Use
the managed Compose variables from the recovery steps with
`/opt/orka-api/current` in place of `/opt/orka-api/active`, then run
`docker compose up -d --no-deps --force-recreate --wait --wait-timeout 120 health-monitor`.
The named `health-state` volume keeps its policies and alert state.

The collector can notify during API or Dashboard outages while its EC2 host is
running. Instance loss, collector loss, or outbound network loss require a
monitor outside that host for notifications. The authenticated view requires
the API and GoTrue to validate the operator's session.

If the collector reports invalid persisted state, stop it, move
`state.json` out of the `health-state` volume to a protected backup, then
restart it. It starts with the default alert rules and an empty history.
