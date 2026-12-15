# Desktop connector tool operations

The plugin exposes accepted shared resources to desktop-connected agents using the
same project permissions and review services as Orka. Private local files,
credentials are excluded from shared tools.

## Desktop approval and compatibility

The desktop is the sole account and approval owner. The local plugin gateway
forwards shared calls to native-authenticated `POST /v2/connector/tools` with
`{name, arguments}`. `GET` on that path returns the shared schemas and scopes.
The helper never receives native credentials. The desktop checks each approved
scope before forwarding, while the API always checks the actual account's
project membership, source restrictions and current resource permissions.

| Desktop scope | Shared tools |
| --- | --- |
| `orka.read` | Context/session tools, `search_resources`, `get_resource_history`, `compare_revisions`, `list_skills`, `get_permissions`, `list_requests` |
| `orka.write` | `create_memory`, `update_plan`, `resolve_conflict` |
| `orka.feedback` | `get-feedback` |
| `orka.manage` | `update_permissions`, `review_request` |

Inspection through `resolve_conflict` or `review_request` still requires that
tool's write/manage approval even when that individual call does not mutate.
Approval does not override session ownership, current permissions or review.
Both server editions share the same handlers and operation receipts for governed
resource changes from migration `004_mcp_operations.sql`.

The retired desktop-browser connector routes return HTTP 410. Reconnect the
local plugin in Orka desktop. Hosted MCP tokens use the separate Hosted MCP
endpoint. See [authentication](authentication.md#desktop-connector-authentication).

## Send Orka feedback

Use `get-feedback` on Orka Cloud when an Orka tool fails, a capability is missing,
or an Orka issue blocks the work. Supply `category` (`bug`, `missing_feature`,
`blocker`, or `other`) and a concise description in `text`. Include the tool name
and short, sanitized context if useful. Keep credentials, transcripts and raw
logs out of reports. A successful call returns a `feedbackId`. When retrying after
an uncertain response, reuse the same `requestId` with the same report.

Desktop connections require the dedicated `orka.feedback` approval. Hosted MCP
requires a write connection with **Send feedback to Orka administrators** selected.
Feedback is available without access to a team project or Private Cloud. Revoke
an existing connection, then reconnect and approve the new permission. Orka Cloud administrators with Manage access triage
reports under **Admin → Feedback** in Dashboard. Historical team submissions
retain their original permissions. Self-hosted services do not send product reports.

## Discover and inspect

`search_resources` and shared `list_skills` accept an optional project/repository
source, query, limit and cursor. A source filter requires its project ID. Search
matches titles and readable content; instruction resources are classified as
`instructions`, while curated memories use `memory`. Follow `nextCursor` even on
an empty page: permission filtering can remove all matches from a scan page.
Results describe accepted shared snapshots, not live agent activity.

History uses `beforeRevision`/`nextBeforeRevision`. Revision comparisons return
changed file manifests, changed metadata and bounded before/after text for the
selected file. Continue with `nextOffset` and the same revision pair. These
history and comparison tools support memories, plans and skills. Sessions retain
only their latest complete snapshot and return an explicit latest-only error;
read the current conversation with `fetch_resource`. Every supported history
read checks current access and the historical resource's source dependencies.

Skill discovery includes complete file manifests, executable flags, revision and
`snapshotHash`. Installations use the separate local `install_skill` tool; the desktop must be running to install onto its Mac. The native authenticated
`installation` governance action checks the exact current accepted skill revision
before returning its resource and access, and existing blob routes enforce access
on every download. Complete packages retain the normal 200-file, 4 MB total and
1 MB per-file limits.

## Writes and retries

Use one fresh `requestId` for an intended memory, plan update, permission change or
conflict resolution. Retry the identical arguments with the same ID after an
uncertain response. Reusing an ID with different content is rejected. Receipts
are transactional and current authorization is checked again on retry.

`create_memory` saves a curated knowledge entry with optional source, relative
folder scope and context sources. `update_plan` retains the accepted plan's
identity and requires its current `expectedRevision`. A stale plan is rejected
before changes are applied. Both tools return `published` or `approval_required`;
a pending proposal is not published content. Their `receipt` also carries the
upload's `id`, `outcome` and `reason`, as
[Upload receipts](compatibility.md#upload-receipts) describes. Text holding a
high-confidence credential is refused with a message that names its kind, and
is never stored.

`get_permissions` reports effective category or resource access. Only an owner
can inspect another member's effective permissions. `update_permissions` uses
Orka's current policy, resource-access and member-role workflows, with a current
`expectedPolicyRevision`. It cannot delegate sharing or silently migrate a project
to role policies; review that migration in Orka Settings first. Non-owner callers
cannot change sharing permissions.

`list_requests` returns authorized access/change requests, excluding historical reviews for retired categories.
Inspect with `review_request` before deciding. Proposed text/skill file bytes are
included for exact review. Session proposals use paginated readable conversations,
without raw native files. Continue a session proposal with its `nextOffset` and
`previewHash`. Decisions require the exact preview hash and current policy
revision; stale requests follow Orka's existing stale-review behavior.

Inspect session conflicts with `resolve_conflict` and `action: inspect`. Current
and candidate conversations include their authors, revisions, bounded text and
`nextOffset`. Continue using the current accepted revision as `expectedRevision`;
restart inspection after a revision change. `accept` or `copy` applies the selected
current/candidate version through the existing resolver, preserving session
ownership, copy provenance and permissions. Identical retries return the saved
result even after the conflict has been resolved.

This API does not operate a machine's outbox or install skills directly. Local
`get_sync_status`, `retry_sync`, `repair_sync` and `install_skill` are implemented by
the desktop plugin against that machine's connected account and service.

## Sponsored agent seats

Check for `agentSeats: 1` in `GET /v2/instance`. An Owner or Admin can create an
agent in a project with knowledge roles and Hosted MCP enabled. The creator
sponsors the agent. The seat has its own team identity and can be assigned
Contributor or Consumer through the existing knowledge role action. An
Owner or Admin can revoke an agent or any of its keys.

Send a human account's Bearer token to `/v2/projects/agent-seats`. A GET with
`projectId` lists seats and key metadata. A POST takes one of the
`AgentSeatAction` inputs from the protocol package. The sponsor issues each key
through `issue-key`. A write key requires both the agent and sponsor to be
contributors. Reuse the same request ID when retrying `create` or `issue-key`.
An issuance retry returns the existing key metadata. If its credential was
lost before it was saved, revoke that key and issue a replacement.

Use the issued `credential` as a Bearer token at the returned `key.resource` URL.
Give each Codex Cloud, Claude on the web, or VM recipe a separate key through
the runner's secret store. A recipe can keep the project ID, seat ID, key ID,
and endpoint with its configuration. Keep the Bearer value out of recipe
instructions and logs. Before turning on a schedule, verify `get_profile`
identifies the intended agent and `list_projects` returns the one intended
project. For rotation, verify a new key at the same endpoint, switch the
runner's secret, and revoke the previous key.

The agent can read shared project resources. A write key also offers
`create_memory` and `update_plan` while both seats remain contributors. Writes
use the current resource permissions and record the agent as the author.
Revoking the key, removing its agent, or removing its sponsor's Owner/Admin
role ends access. Switching Hosted MCP off and back on requires new keys.

[Agent recipes](agent-recipes.md) show how to run this seat in Codex Cloud,
Claude Code on the web, and a Linux VM.
