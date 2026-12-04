# Orka v1

Add or join a project, choose what to share from this Mac, map it to a local folder, and inspect **Memories, Skills, Sessions, Plans**. Sharing choices control automatic uploads from this Mac. Local browsing and authorized incoming sync continue under either choice. Editing opens your existing editor. Settings contain project sharing, the sync interval, background service, and connected devices.

Governed projects add resource permissions, private memory candidates and reviewed
publication. See [sharing and private memory](governed-sharing.md) for setup,
agent operations and migration. There is no background conversation extraction or
private memory sync.

## Menu bar and background operation

Closing Orka's main window keeps the app running. Click the white Orka icon in
macOS's menu bar to see project and queued-change counts, sync health, and
current sync progress. Choose **Sync now** to request a sync through the same
native service used by the main window. **Open Orka** and the Dock icon restore
the workspace; Escape or clicking elsewhere dismisses the panel. You can also
choose **Window → Sync overview** or press **⌘⇧S** to reach the same panel
from the keyboard.

Choose **Quit Orka** to exit the app. Unsaved Settings are confirmed before
closing or quitting.

## Develop

Requires macOS 12+, Node 24+, Rust, and Apple's Command Line Tools.

```sh
npm ci
npm run dev:profile
```

Double-click `Open Orka.command` in the repository root to start the worktree-aware development launcher. It selects a stable profile for the checkout and a free frontend port. Keep its Terminal window open while developing. The installed release app does not show frontend development changes. See [multiple profiles and worktrees](development.md#multiple-profiles-and-worktrees) for concurrent test clients.

Choose Orka Cloud or Self-hosted, configure its HTTPS service URL, sign in with a supported method, create a project or join using an owner's invite, then choose this Mac's folder. Install the app in its permanent location before connecting folders: native hooks and the login agent refer to that executable. Enable the installed project hooks through each tool's native trust UI. Orka preserves other hook entries and makes a first-install backup.

Storage starts fresh at `~/Library/Application Support/com.orka.v1/`. Older development caches and the old `workspace` database schema remain untouched. Accounts have separate SQLite caches; credentials live in macOS Keychain. Do not run the previous development sync agent alongside v1.

Developer worktrees can use isolated local state through the CLI. This is not exposed in the app. See [development setup](development.md#multiple-profiles-and-worktrees).

## First-prompt context in T3 Code

For a T3 Code provider running Claude on the same Mac as Orka, set up the launch plugin once. Sign in to Orka and connect the main checkout, then run:

```sh
/Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-claude-worktree-plugin
```

In T3 Code, open **Settings → Providers → Claude → Launch arguments**, and add `--plugin-dir "<printed directory>"` alongside any existing arguments. Repeat the Orka command if you move the app. When you change Orka accounts or services, run it again and replace the prior Orka plugin path in Launch arguments.

T3 Code loads the plugin when a Claude session starts. In a registered worktree of a connected source, the hook adds applicable project decisions on resume and authorized Orka context before Claude processes the first prompt. It uses the user's existing Claude configuration and respects settings that disable hooks. New worktrees use the configured provider automatically. The launch plugin delivers context without editing Claude's settings files. Separately, background worktree setup still copies skills and installs hooks in eligible worktrees while preserving user-owned settings files.

## Project names

**Settings → General** has one **Project name** field. For the owner, editing it
updates the shared project name. Members who still use that name see the update
after syncing.

For a member, the same field saves a personal name on this Mac. It works offline,
stays private to the current account, service, and Mac, and survives owner renames.
Choose **Use shared name** and save to follow the owner's latest name and future
changes again. The owner always sees and edits the shared name. Renaming leaves
connected folders, repository names, project IDs, and links intact.
Shared renaming requires backend 0.5.1 with the `rename` project capability;
personal names also work with earlier compatible services. No data migration is
required. The desktop pins the matching versioned 0.5.1 backend packages.

## Native resources

Sessions, Memories, and Plans list every item in one table that scrolls under a
fixed toolbar, with no pages to step through. **Search** matches titles, paths,
and agents. **Filter** narrows by status, owner (**Updated by** on Memories),
repository, and location (**On this Mac** or **Shared with team**). Sessions also
filter by agent and by type (forks or originals). Memories also filter by agent
and by kind. **Sort** orders by last updated (the default, newest first), name,
status, repository, or owner. Ownership stays with the original owner when
someone else edits an item.

Local items remain visible when automatic sharing is off. **On this Mac** means
an item has not been published; viewing or opening it does not share it. A shared
session can have newer private turns on this Mac without updating its published
snapshot. Unshared items from another Mac are available only on that Mac. The
local list refreshes independently of synchronization and remains usable offline.
Use **Refresh local items** to check for changes without uploading anything.

- Instructions: `AGENTS.md`, `AGENTS.override.md`, and `CLAUDE.md`, including nested project instructions. `CLAUDE.local.md` is excluded.
- Claude auto-memory: the project's native memory directory, respecting `autoMemoryDirectory`.
- Codex learned memory: rollout summaries with a project `cwd` from both `memories/` and `memories_v2/`, and v1 durable entries whose referenced summaries all belong to that project. Copies of the same thread are grouped under one item. Mixed, global, or unattributable memory is excluded. Orka never overwrites Codex's generated memory stores.
- Shared memory is cached under `<project>/.orka/memory/` with a Markdown index. Local hooks expose it to both tools without network calls or inference.

Automatic context uses the current prompt to retrieve up to four relevant memory
excerpts. Session start supplies the local agent bridge without injecting a recent
history bundle. Unchanged excerpts are delivered once per native session; changed
facts can be delivered again. Both legacy and governed projects use this path.
The bridge's `context` action accepts a `query` for explicit task-specific retrieval.
Matching is conservative lexical retrieval, so a task with no clear match receives
no automatic memory excerpts.

Codex summaries use their source thread identity, and summaries already represented
by accepted consolidated entries remain supporting evidence rather than separate
context. Existing source files and shared history are preserved. The generated
index contains a compact catalog instead of long rollout prefixes. Instruction
discovery excludes generated, runtime, backup and vendor folders and honors Git
ignore rules. Local instruction candidates from excluded sources are dismissed
with their contents retained; submitted requests are not changed.

- Skills include `SKILL.md`, scripts, references, binary assets, and executable flags. Orka materializes both `.agents/skills/<name>` and `.claude/skills/<name>`, tracks both copies, and merges changes from either. Package limits are 200 files, 1 MB per file, and 4 MB total. Symlinks and unsafe paths are rejected.
- In Skills, **Add skills** in the toolbar opens a popover under the button. It scans Codex's configured home (`CODEX_HOME`, otherwise `~/.codex`) under `skills`, `~/.agents/skills`, and Claude's configured home (`CLAUDE_CONFIG_DIR`, otherwise `~/.claude`) under `skills`, including nested skill folders. Search by name, tick one or more skills, and choose **Add N skills**. **Select all** applies to the current search; selections survive filtering. Pointing at or focusing a skill shows its description, file count, and path beside the popover. Skills already in the project, or that cannot be read safely, are hidden until a search matches them; they then appear dimmed with the reason and cannot be selected. Every open reads the folders again. A batch scans once, waits for one workspace lock, and reports each result independently. Successful skills are installed and leave the list. A skill whose folder changed since the list was read stays selected with **Try again**; a failure that a retry cannot fix, such as a name already in the project, clears that selection and is explained in a toast. The popover cannot be closed while skills are being added. With more than one connected repository, **Add to repository** chooses the destination; changing it clears the selection and reads the folders again. Complete packages are copied into both project skill folders; global originals and existing project skills are preserved. If sync or another project operation is active, adding requests priority and waits up to five minutes instead of immediately failing. Sync yields between completed project scans, uploads, and resource updates, so the import can proceed without interrupting a write. A yielded sync resumes later and keeps its previous completed-sync status. Account, folder, and sharing settings are rechecked before copying; a wait timeout leaves files unchanged and can be retried. A connected project folder is required. With automatic Skills sharing enabled, imports queue automatically for publication, including projects with resource permissions. The server publishes directly when the user has permission; otherwise it creates an approval request only when suggestion permission allows it. The current server permissions are checked on upload, so cached publishing rights cannot bypass a later permission change. Offline work retries with the same saved request after restart. Choosing **Only when asked** pauses automatic uploads of queued imports. A confirmed upload marks the exact unchanged package as installed on its author’s Mac in the selected repository, including projects containing multiple repositories. After imports and incoming skill changes, Orka refreshes Codex’s skill catalogue using its app-server with `forceReload`. Refresh requests persist across restarts and failures appear in the project’s sync issues until a later retry succeeds; a refresh failure does not undo installation or repeat the cloud upload. Older Codex versions without this method retain filesystem discovery. Existing installed skills receive a one-time catalogue refresh after upgrading Orka. On teammates’ Macs, sync installs authorized shared skills and clean updates into both skill folders in the connected repository under either sharing choice. Existing local edits, conflicting copies, unsafe paths, and incomplete installations remain protected and appear as sync issues for resolution. Queued sharing does not appear as a manual candidate review. Permission and conflict failures stay visible in sync issues. Legacy projects continue to queue normal sync. Under **Only when asked**, additions stay on this Mac until explicitly shared. Local additions appear immediately in the main Skills tab, marked with a laptop icon for **On this Mac**, with readable package files. For imported global skills, the row description says **From your global skills** when pointed at or focused. The reader shows a **Global** badge. This local origin marker remains after sharing; earlier imports are recognized once by matching their package contents against a global skill, then cached without reading chat history. A fresh import of a previously deleted shared skill appears locally while the old shared deletion stays unchanged. They contribute to the sidebar count and are replaced by one shared row after publication. Rows and reader details distinguish **Sharing queued**, **Awaiting approval**, **Sharing paused**, and **Sharing blocked** from **On this Mac**. Sharing review remains separate from browsing.
- The main Skills tab lists skills in a table: name, repository, who shared it, and one status. A people icon marks a skill **Shared with team** and a laptop icon one **On this Mac**. When a skill is in several states the most urgent status shows. **Search** matches skill names. **Filter** narrows by status, the person who shared a skill, repository, and location; several options can be ticked in one category, each active category shows as a chip, and **Clear all** removes them. **Sort** orders by name (the default), status, repository, shared by, or last updated, in either direction. Search, filters, and sort last while the app is open. Every row has a more button with the same actions as a right-click.
- Plans include project Markdown files under `.codex/plans/` and `.claude/plans/`, plus Claude's project-relative `plansDirectory` from user, project, and local settings. Global native plan files are included only when a project session references them through provider metadata or tool inputs. Unreferenced global plans remain private. Codex proposals (`<proposed_plan>` and completed `Plan` events) and `update_plan` progress lists are extracted from complete session history, including paginated history. Claude `ExitPlanMode` inline plans are used when no referenced plan file is available. Each session keeps its latest proposal and progress list; prior revisions remain in shared snapshots.
- The Plans tab supports search, filters, formatted Markdown, revision diffs, editor access, links, and ZIP import/export. Plans are bounded to one non-executable UTF-8 Markdown file of at most 1 MB. Project plan files sync into the receiving Mac's project plan directory. Referenced global plans and session-derived plans sync into `.orka/plans/`, without changing native session history. Existing native plan files remain bound to their original paths on the source Mac. Edits to cached plans sync as ordinary text changes; unchanged session history does not revert those edits. A new native proposal or progress update produces a new revision. Rebuild the native app and deploy the updated API before using plans across Macs; older API versions reject the new resource kind visibly.
- Sessions use complete JSONL snapshots and local native-ID mappings. Services advertising `sessionLatestOnly: 1` retain the latest complete shared snapshot, including its conversation and inherited native history. Publishing an update supersedes its earlier shared version; session revision browsing and comparison are unavailable. Unresolved conflicts and pending reviews remain protected. Incomplete tails wait for a later scan. The translation layer recognizes Claude and Codex legacy/paginated structures independently of producer patch versions. One shared reader normalizes titles, conversations, and handoff transcripts while preserving original records, tool data, and metadata. See [session compatibility](session-compatibility.md) for the design, version matrix, native import strategies, and limits.

In a session, select **Transcript** to scroll through messages and tool records. More text loads as you scroll. If a read takes time, placeholder lines appear where the text will arrive. If a page fails to load, **Retry** keeps your place and reads that page again. If the session has changed, the reader opens the new version from the beginning. Use **Start** or **End** in the transcript header, or press Home or End while the transcript has focus. If the transcript exceeds the preview limit, use its download button to save the full ZIP. When previewing a conflict, **Download incoming version** saves the version on screen.

Native sessions above the 128 MB upload limit appear in **Sessions**. For plain Codex, Claude Code, and Pi transcripts with self-contained history, Orka opens **Transcript** directly and reads the original file on this Mac as you scroll. Open compressed Codex transcripts and those with inherited history in Codex. Uploads, updates to the shared snapshot, and new browser handoffs are unavailable for the oversized version. If you shared an earlier snapshot, teammates can still open it.

Synced Codex and Claude Code sessions stay in Orka's library. Explicitly opening a cached session in its original provider adds a local native copy. Incoming revisions remain available in Orka and preserve existing native conversations. Copies imported by earlier Orka versions remain in place.

When you open a Codex session, imports use the receiving app server's capabilities. Paginated receivers get an independent paginated copy with complete inherited history; older servers that explicitly lack pagination use a legacy copy. Optional project/naming methods do not block import when absent. Claude files are installed with durable retry identities in its project history, and Resume opens them with `claude --desktop --resume`. Unknown formats and unsafe lineage remain preserved and visibly blocked. Native Desktop sidebar behavior and physical two-Mac verification remain release checks.

Use **Open in Codex** or **Open in Claude Desktop** in a session's reader to resume in its source desktop app. The arrow offers Terminal and installed supported alternatives, **Continue in** the other provider, and **Download session (.zip)**. App icons come from the applications installed on this Mac. Terminal choices keep the original provider and exact session. An alternative selection does not change the default. iTerm2 asks you to review the command; if Warp cannot confirm startup, Orka shows the exact command to copy and run there. Check that the session is not already open before running a fallback command. Download works from an accessible cached session even when its repository folder is disconnected.

To open a session from a shell, copy its session link in Orka. Set `SESSION_ID` to the last UUID in the link.

```sh
/Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-open-session "$SESSION_ID" codex
/Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-open-session "$SESSION_ID" claude terminal
```

Choose `codex` or `claude` and optionally `desktop`, `terminal`, `warp`, or `iterm2`. The default is `desktop`. A terminal handoff to a different provider can send the initial prompt immediately. The [Orka plugin](../plugins/orka/README.md#selected-sharing-and-handoffs) also exposes `open_session` for explicit requests.

Same-tool resume uses native history. A cross-tool handoff exports a Markdown transcript and opens the target app's new-session composer with the prompt and project folder: `codex://threads/new` for Codex and the documented `claude://code/new` link for Claude. Confirm the folder and send the prefilled prompt to start the new conversation. Orka does not create or name an empty Codex rollout before the first message, or convert internal conversation state. A teammate's continuation is promoted durably to a new Orka identity with an owner activity notice. On latest-only services, promotion uses the exact cached source snapshot even if the teammate has since published an update. Hooks detect continuation immediately; scans also catch modified teammate snapshots.

Use **Share handoff link** from a session’s menu to give someone a browser link. On services that support attachments, Orka selects up to 50 eligible project skills by default. Use **Select all** or **Clear** in **Project skills**, or change individual selections before creating the link. The handoff prompt lists the selected skills, and **Download ZIP** includes their redacted `SKILL.md` and supporting text files under `skills/`. The archive is reference material. Anyone with the link can view the handoff and download its contents until it expires or you revoke it.

Project/resource links require project membership after sign-in. Invites are owner-issued, single-use, and expire after 24 hours. ZIP bundles contain a manifest, hashed file blobs, and an exported transcript for sessions. Import verifies paths, hashes, sizes, and modes before queuing changes.

On an upgraded server with a public service URL, **Invite member** copies a browser link. Open it and click **Open Orka**, or paste it into **Join project** in the app. The app keeps the invite through sign-in and asks you to review sharing before joining. If it belongs to another service, explicitly switch and sign in there first. Previewing the link does not consume it. Older servers retain desktop links and raw tokens. See [browser project join](browser-project-join.md) for implementation and release checks.

## Sync

Open the sync status in the workspace header to see current activity at the bottom
of the Sync panel. Local checks show the project and file being checked without
estimating a percentage. Upload and apply batches show a progress bar and completed
item count when their total is known; counts apply to the current phase. Connecting,
pulling updates, and other work without a known total show activity text instead.
The footer updates while the panel is open, stays visible below scrolling issues,
and clears when the pass finishes or fails. The header shows **Syncing…** during
active work, so you can close and reopen the panel without losing progress.

The attention count belongs to the selected project. A resource with a failed
upload, local edits, and an incoming update appears once, with its related details
kept together. Requests awaiting your decision contribute to attention; your own
submissions waiting for another reviewer do not. Completed request decisions and
session-copy notices remain available in history without keeping the sync warning
active. Retrying a project's uploads leaves other projects' failed operations
unchanged. A version conflict still needs review against the current shared
version.

Older local draft snapshots move to history only when the accepted revision and
the current local files establish that the installed version is current, with no
pending operation or conflict requiring those drafts. Their content is retained
for inspection. Differing files, queued changes, incomplete installations, and
unresolved session branches stay preserved for review. A matching existing
instruction file can establish its installation baseline without being rewritten;
an incoming instruction change still requires local review.

### Queued memory edits

Orka can keep facts that apply to different environments. A memory created as an exact copy of a designated source can follow a verified revision of that source. When the evidence leaves a conflict open, the service saves both versions and sync continues without an owner prompt. The accepted file stays available in history. Orka omits disputed publisher memories and memories that depend on them from new agent context until the evidence settles the conflict. A suggestion still follows the project’s sharing permissions.

Older services may show the edit in **Reviews** or keep an oversized upload on this Mac. When the service gains support for quiet holds, Sync retries the saved snapshot automatically.

### Opt-in project sharing

Create and Join offer independent **Share automatically** and **Only when asked**
choices for Memories, Sessions, Plans, and Skills. Memories and Skills default to
**Share automatically**. Plans and Sessions default to **Only when asked**.
Existing choices are kept. In **Settings → General → Sharing**, each selection
saves as you make it for that project and account on this Mac.

Automatic publication indexes only selected ordinary categories. Browsing Sessions,
Memories, and Plans also discovers local content in a separate private catalog,
without enabling sharing, queuing uploads, or creating review requests.
Switching projects or collections reuses recently loaded local items. Local
discovery refreshes follow the interval in Settings, independently
of sharing choices. Changing the interval updates that timing; manual refresh
remains immediate. Existing items and counts stay visible while updates load.
In governed projects, automatic
memory and skill sharing publishes discovered changes for owners and publishers,
or submits them for approval for suggesters. Read-only content remains local.
**Only when asked** pauses automatic uploads for the category. Local items stay
readable, and authorized incoming content continues to sync. Shared skills and
clean updates install automatically into both skill folders in the connected
repository. Conflicting edits stay available for resolution, and shared
instructions still require local installation review.

Plans can be shared without full sessions. The scanner reads relevant history
locally to find plans. Selecting **Share automatically** for Sessions shares
complete conversations, including any plans or context in the transcript.

In Orka Cloud, open **Library** in the web Dashboard to browse the skills, plans,
and sessions shared with your active projects. Search by title and filter by
project or repository. Open an item to read it in the browser.

Project owners and eligible artifact authors can choose **Manage public link**
from a shared item’s actions in Orka for Mac or in the Dashboard. Review the
shared revision before creating the link. Anyone with it can read the title
and the skill’s `SKILL.md`, plan text, or readable session conversation without
signing in. Copy the link when you create it. Replace or revoke it from the
same action. Publishing a newer revision ends access through the older link.

ENVs remain a separate encrypted, manual workflow. Checking ENVs allows the project’s ENV tools; it does not scan dotenv files, publish a set, choose recipients, or approve a device. Review keys and recipients in the ENVs tab before publishing. Turning ENVs off also blocks native publication retries. Rebuild the native app and restart its background agent to apply these checks; no cloud migration is required.

A single launchd agent runs at login and after the window closes. The UI communicates through SQLite commands/status; it never starts its own sync loop. A file lock prevents a second daemon.

Default interval: 15 minutes, adjustable from 1 to 1440 minutes. Startup, Sync now, and retries after reconnect also trigger checks. The daemon scans and persists local changes before contacting the service, uploads immutable retry IDs, pulls a project cursor feed, and atomically materializes accepted revisions. Failures use bounded retry backoff; terminal rejections remain visible. Missing or replaced roots, unreadable directories, and incomplete scans cannot cause deletions.

Memory uses three-way line diffs: additions and uncontested deletions apply directly, while replacements and overlapping edits use JEV with the existing, proposed and base text as context. JEV can retain the current text, accept the update or keep both. Missing keys, provider outages and uncertain decisions preserve the local edit, cached content and original queued request for retry. A recognized memory-consolidation failure pauses that resource while independent uploads and downloads continue. The app stays connected and shows the pending request under Failed uploads; the background agent retries it with bounded backoff. Upload batches rotate through the queue so a backlog of more than 100 pending memories cannot permanently block later changes. General service, authentication and network failures still stop the pass. The service needs a server-side `JEV_API_KEY`; the desktop never receives it.

Legacy projects retain three-way line merging for plans and skill files. Governed
instructions, skills and plans reject stale publication bases. Authorized shared
skills install and update automatically. Changed instructions require explicit
local installation review. Snapshots and tombstones remain available for history
and retries. Orka leaves Git commits to you.

File errors are isolated to the affected item. Unreadable or unsafe skills, stale bindings, missing or corrupt cached uploads, failed downloads, and invalid memory entries remain visible for retry while independent work continues. An unavailable or replaced project folder pauses that project's filesystem work without stopping other projects. Download metadata is saved before blobs are fetched, so missing blobs retry after a restart even when the feed cursor has advanced. Verified source or downloaded bytes repair corrupt cache entries. Queued edits, local files, installation recovery records, and existing path and permission checks are preserved.

The repair engine runs before connecting to the service. It reconnects verified completed imports to native histories that moved into the archive, acknowledges deletions that are already complete, and preserves archived status. Archiving or unarchiving an unchanged teammate session does not publish a new owned copy. Changed local history, active edits, conflicts, queued requests, incomplete installs, and changed project roots retain their protections. Missing upload-cache bytes are fetched from an authorized cloud copy and verified before the original request is retried; unavailable bytes are never replaced with empty or newer content. For a single foreground repair-and-sync pass, run the app executable with `--orka-sync`; it uses the selected account/service and the same workspace lock as the daemon.

Sessions never line-merge. Incoming updates/deletions stay staged while a session is open. Stop is a turn boundary, not a close signal. Conflicts are visible to members; the session owner can choose Keep or Override, and a candidate owner can preserve their candidate as a copy. Resolution checks the current revision; simultaneous choices receive a refresh error instead of silently overwriting each other.

## Services and verification

Use Orka Cloud or your own [Docker Compose server](../server/README.md). The public repository includes the server source and deployment tools; see [hosting and authentication](hosting-and-auth.md).

Follow [CONTRIBUTING.md](../CONTRIBUTING.md) for desktop checks. The browser suite uses fixtures. Native service integration and two-Mac acceptance remain separate release checks.

### Project ENVs

ENV sharing is currently disabled in the desktop UI. Native encryption and compatibility code remains in place, but the current app does not expose the ENV workflow. Native tests use synthetic data and isolated storage.

### Email invitations

In **Settings → Members → Add Member**, enter a teammate's email and select
**Send invitation**. Onboarding's **Invite teammate** action opens the same form.
The teammate must sign in with the verified email address that received the
invitation. It works once and expires after 24 hours.

On an updated service, Owners and Admins can see active email invitations under
**Settings → Members → Pending invitations**, with the recipient and expiry.
Close **Add Member** after sending to refresh the list. Invitations disappear
after acceptance or expiry when the list refreshes; joining links do not name a
recipient and are not listed. Invited teammates receive Member access only after
accepting.

Choose **Link** in the invitation method control to create a joining link. Servers without email
delivery open directly on **Copy joining link**. Delivery errors preserve the
entered email and allow switching to a link. Invites retain your service's signup
policy; an instance with signup disabled still needs operator-provisioned accounts.

## Private Cloud

On a service that offers Private Cloud, right-click one of your items and choose
**Save to Private Cloud**. Review the snapshot and confirm the save. In the
signed-in Dashboard, open **Account → Private Cloud** to find and remove your
copies. A private save does not publish to any team project. You can still
choose **Share with team** and follow the project's sharing policy separately.

In **Settings → Connections**, open **Save all to Private Cloud** to
make a one-time copy of your eligible items from connected projects. The bulk
save keeps existing private copies. **Allow read-only access via MCP** applies
to all private copies. Each agent still needs your approval before it can read them.

A new private session copy stores the readable conversation in a compressed
format. To include tool calls and results for a specific session, turn on the
option in its preview. Under **Settings → Profile**, change the default for
future cloud copies on your account. This preference also applies to team shares
on services that offer compact team sessions. Existing copies keep their saved
contents until you explicitly update or remove them.

Cloud connections need separate authorization to read Private Cloud. A saved
transcript can give a cloud agent context in a new session. Original native
sessions remain available through the existing desktop open and resume flows.

## Right-click item actions

Right-click a resource, project option, member or source folder to see actions
for that item. Resource collection and Recent Updates rows also provide an **…**
button. Available options depend on the item's local/shared state, connection and
permissions. See [item actions](context-menus.md) for snapshot sharing, reviewed
shared deletion and keyboard access.
