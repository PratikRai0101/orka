# Project source folders

The shared server core implements source folders for both OSS and managed APIs.
`GET /v2/projects` includes `sources: [{id,name}]` and `sourceModel`. Absolute paths
and filesystem identities belong to each desktop cache and are never accepted
by the source-registration schema.

Owners register up to 100 sources with
`POST /v2/projects/sources {projectId,sources:[{id,name}]}`. Registration is atomic
and retryable with the same IDs; reusing an ID with different metadata fails.
Membership and governed-client checks apply. Members may locate an existing
source locally; registering a new shared source requires ownership.

When `/v2/projects/capabilities` advertises `sourcesRemoval: 1`, owners can use
`POST /v2/projects/sources/remove {projectId,sourceId}`. Removal is idempotent and
returns `{sourceId,removedAt}`. Migration `005_source_removal.sql` adds the nullable
timestamp. The source remains in the catalog with its name and `removedAt` so
existing resources, snapshots, ENV signatures and history retain their identity.
Clients hide removed sources from connection and publication destinations and
clear their local binding when the catalog refreshes. Removal does not delete
local folders, downloaded code or shared content.

Removed sources cannot receive new changes, repository links or ENV versions.
Their GitHub binding is cleared and active repository access requests are
canceled. A removed source ID cannot be registered again; add a new source to
connect that folder later. Only active sources count toward the 100-source limit.
Existing upload receipts and read access to previously shared history remain
valid. Deploy the additive backend migration before exposing removal in a client;
older services retain local disconnect only.

When `/v2/projects/capabilities` advertises `sourceRemoteKey: 1`, a source can be
pinned to one Git repository. Any member may call
`POST /v2/projects/action {action:"set-source-remote",projectId,sourceId,remoteKey}`
with the same hashed remote used for the project-level hint
(`sha256("orka-remote-v1:" + normalized remote)`). The first value wins. The
response `{sourceId,remoteKey}` always contains the stored pin, even if another
Mac set a different value. A pin and GitHub link can coexist when the pin
matches the current clone URL or a known previous clone URL of the same
GitHub repository. Linking a different repository requires clearing the pin
first. Owners can
clear a pin from **Settings → Source folders → Reset Git repository**, which calls
`{action:"reset-source-remote",projectId,sourceId}`. A validated connected folder
can set the pin again on its next sync. Removed sources and inactive projects
refuse both actions.
The catalog includes `remoteKey` on a pinned source and omits it otherwise.
Migration `015_source_remote_key.sql` adds the nullable column. Older desktops
never set it and keep connecting folders as before; desktops check the pin only
when the capability is advertised.

When `/v2/projects/capabilities` advertises `sourcesMerge: 1`, project owners can
send `POST /v2/projects/sources/merge {projectId,sourceId,targetSourceId}` to
combine duplicate source entries with the same repository identity. The
destination needs a verified GitHub link. The other source must have either
that same GitHub ID or a saved fingerprint matching the destination's current
or verified former address. A successful response contains
`{sourceId,mergedIntoSourceId}`. Repeating the same merge is safe.

The catalog keeps the original source ID and adds `mergedIntoSourceId` so
supporting clients group history under the destination and use it for new
connections. The merge only changes the source catalog. Resources, versions,
review requests, signed ENV and access rules retain their original identities.
Clients that predate the merge capability can still read and sync those
original source IDs.

When GitHub repositories are enabled, `sourceRepositoryRecovery: 1` advertises
verification and in-place repair through `POST /v2/github/action`. A client sends
`verify-source` with `projectId`, `sourceId` and the checkout's `remote` name
(`owner/repository`). An existing GitHub link is verified against its repository
ID. A match refreshes its URL without changing the binding revision. If GitHub
reports a different ID, the selected checkout cannot be used for that source.

For a source with only a fingerprint, owners can also send `previousRemote`
when the old address is different. The old address must match the saved
fingerprint and GitHub must resolve both names to the same ID. The confirmation
sends `repair-source` with both names and the preview's `expectedRepositoryId`,
`expectedRemoteKey` and `expectedRevision`. The service rechecks the evidence and
updates the binding atomically. Concurrent retries for the same change return
the saved binding. The source ID, original fingerprint and its data remain in
place. A temporary lookup failure, missing permission or lost redirect leaves
the binding in place for another attempt. This repair neither grants GitHub
access nor combines two different repositories or sources.

Resources include optional `sourceId`. The source must belong to the resource's
project, cannot change after creation, and participates in logical-path
uniqueness. An omitted source denotes a project-level resource; desktop
filesystem materialization requires a specific connected source. Source identity
survives receipts, snapshots, conflict candidates, reviews, and pull events.
New ENV manifests can include a signed source ID, checked against the project
and immutable across revisions. Existing signed ENV histories remain unmodified.

## Coordinated migration to 0.5.0

Stop writers and back up PostgreSQL plus blobs using the deployment runbook.
Build the new packages, run `npm run migrate` to install schema migration 006,
then run `npm run migrate:sources` to inspect the existing projects. Apply with
`npm run migrate:sources -- --apply`. The data migration runs transactionally,
locks affected tables, and is idempotent. New projects already use source model 1
and are excluded from this legacy conversion.

Legacy projects get one default source with ID equal to the project ID. Resource
IDs, revisions, membership, and access policy remain stable. Resource payloads,
snapshots, conflict candidates, and events acquire that default source. Pending
exact-preview requests become stale and must be resubmitted. Signed ENV headers
retain their original bytes; a missing historical ENV source resolves to the
default source. The desktop has a separate explicit SQLite migration; run it on
each Mac before restarting sync. See the desktop's `docs/multiple-repositories.md`.

Both editions require the matching desktop for the new source model. The scripts
do not deploy images or migrate a running production service automatically.
