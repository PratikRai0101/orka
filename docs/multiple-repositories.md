# Multiple repositories in a project

A project contains named source folders. Source IDs and names are shared through
the API; each Mac stores its own path and filesystem identity for each source.
Git transfers repository code. Orka synchronizes context inside the selected
sources and preserves the existing sharing and resource-approval rules.

Create a project and use **Add folders** to select several directories, or
**Scan parent folder** to list repositories directly inside a directory. Scan
results require selection. Scanning recognizes both `.git` directories and files,
does not follow directory symlinks, and does not recursively include unrelated
repositories. Ordinary folders can be added through the folder picker.
The top of a disk or drive, a home folder or a folder containing it, the
Library folder and system folders are refused. Settings notes a connected
folder that is not in a Git repository, since Orka matches folders across Macs
by their repository.

Use **Settings → General → Source Folder** to attach more repositories, locate a shared
source on this Mac, or disconnect one source. In the source’s options menu,
**Disconnect folder on this Mac** preserves the checkout and shared source.
It waits only for that folder's own unsent changes; changes queued for other
folders do not block it.
Owners can choose **Remove source folder** on updated services to stop syncing
that source for everyone. Existing local files and previously shared content are
retained; the removed source cannot be reconnected or accept new uploads. Adding
the repository again creates a new source identity. If another Mac still has
queued changes for a source when it is removed, Orka keeps those snapshots in
**Changes on this Mac** instead of leaving a permanently blocked upload queue.
Queued changes for other sources continue normally. Owners register shared sources;
members connect their checkout using Locate folder. Paths can differ between Macs.
Two source folders cannot cover the same or overlapping local directories.
A folder newly connected on this Mac waits three minutes before its first sync,
including after cloning from GitHub. A folder chosen by mistake can be
disconnected before sync scans it. Folders chosen during first-run setup sync
right away, because setup already asks you to review them first.
Settings shows when it starts and offers **Sync now**; reconnecting a folder
that was already connected is not delayed.

On services that advertise `sourceRemoteKey`, the first Git checkout any member
connects to a source pins that source to its repository, by the same hashed
remote used to suggest projects during onboarding. Other Macs can then only
connect a checkout of that repository, over SSH or HTTPS, including a linked
worktree; a folder of another repository, a plain folder or a repository
without a remote is refused, and a same-named folder of another repository is
not matched to the source by name. Workspace sync also pins eligible checkouts
that were already connected. A connected checkout with a conflicting pin stays
attached. Orka pauses local writes and keeps that folder's queued changes until
the conflict is resolved. A previously verified checkout can temporarily lose
its remote settings, but an unverified checkout must match the pin before it
can sync. Owners can reset a pin after a repository moves. Older services keep
the previous behaviour, and older desktops ignore saved pins.

Services with GitHub enabled can also [link and clone repositories](github-repositories.md)
without an existing local checkout. GitHub repository access and app installation
remain separate from Orka project membership and context permissions.

Use **Reconnect folder** beside a connected source to confirm its existing folder
after a replacement or a stale connection warning. This preserves queued changes;
changing the path still requires disconnecting first. On macOS, new connections
use the volume's persistent UUID and directory ID, so disk device renumbering does
not invalidate them. Older connections upgrade during catalog refresh only while
their original device and directory IDs still match. If those IDs already differ,
select the existing folder once to reconnect; Orka does not silently trust it.

Memories, Skills, Sessions, and Plans show a **Repository** column and filter by
repository from their own **Filter** menu. On Memories, Sessions, and Plans, the
column and its filter appear when the project has more than one repository. On
Skills, they appear when any skill has a repository. Each page keeps its own
search, filters, and sort. Sessions and Memories also filter by **Agent**; Plans
has no agent filter. Home continues to show recent updates across the project.

ENVs keep the **All repositories** dropdown in the top bar beside sync status
when the project has more than one repository. The ENV selection stays while you
move between pages in a project and resets when switching projects, accounts, or
services. Repository names appear in the table column and alongside ENV sets.
Long names truncate with the full name available on hover. ENV filters preserve
unpublished drafts and hide revealed values when the selection changes.

Resources carry their source identity through upload, review, conflict,
download, installation, and session resume. Identical relative paths in different
sources stay independent. A disconnected source remains readable in the catalog;
local writes require its connected checkout. An unavailable or replaced folder
pauses writes and deletion discovery for that source while other sources scan.

Global-skill import chooses a destination repository. New encrypted ENV sets
also choose a repository; that source ID is part of the signed manifest and
cannot change in later revisions. Preview and apply resolve that repository's
local folder and require a new preview if the binding changes. Encryption,
recipient approvals, and manual publication remain separate from background sync.

## Migrating existing projects

Version 0.5.0 uses the new source structure. Stop the API, desktop, and background
sync agents before migrating. Back up the server database and blob storage and
verify a restore using the existing operator procedure. The scripts migrate
data; they do not deploy either application or stop a running daemon.

1. Build the matching API and run its normal schema migration, then run
   `npm run migrate:sources` for a data dry run and
   `npm run migrate:sources -- --apply` to convert existing server projects.
2. On **every Mac**, run
   `python3 scripts/migrate-project-sources.py --database /path/to/account.sqlite`
   to inspect a cache, then repeat with `--apply`. Run this separately for each
   account/service cache. The apply command creates a private SQLite backup.
3. Start the matching API and desktop and sync before adding additional sources.
   Review and resubmit any pending suggestions invalidated by migration.

Each migrated project gets a default source whose ID equals the existing project
ID. Native resource IDs remain stable; local paths are retained only on that Mac.
Server resource snapshots, conflicts, and event history gain the default source
ID. Pending exact-preview requests become stale. Local queued resource changes
get fresh retry IDs, pending drafts return to local review, and pull cursors reset.
Both data scripts are idempotent. Signed historical ENV headers are retained
unchanged and resolve to this default source, preserving signature verification.

The runtime does not transparently convert old project caches. Coordinate the
desktop and backend update; older clients are outside the 0.5.0 support contract.
OSS and managed servers use the same schema, migration, and source validation.

## Local backend candidates

The desktop still consumes checksum-pinned backend tarballs. For local development
with uncommitted backend work, run `npm run build` and
`node scripts/package-release.mjs --candidate` in the API, then
`npm run backend:update -- v0.5.0 /path/to/release-artifacts` in the desktop (maintainer access required; only the client protocol is imported).
Candidate manifests record the base commit and a source-tree SHA-256, explicitly
identifying uncommitted source. They are accepted only from an explicit local
release directory. Release packaging without `--candidate` still requires a clean,
committed source tree. A local candidate is not a published server release.
