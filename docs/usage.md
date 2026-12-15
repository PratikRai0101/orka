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
bun install
bun run dev:profile
```

Double-click `Open Orka.command` in the repository root to start the worktree-aware development launcher. It selects a stable profile for the checkout and a free frontend port. Keep its Terminal window open while developing. The installed release app does not show frontend development changes.

Choose Orka Cloud or Self-hosted, configure its HTTPS service URL, sign in with a supported method, create a project or join using an owner's invite, then choose this Mac's folder. Install the app in its permanent location before connecting folders: native hooks and the login agent refer to that executable. Enable the installed project hooks through each tool's native trust UI. Orka preserves other hook entries and makes a first-install backup. OpenCode 2.4 or later gets the same hooks from one global plugin: select **Install** next to OpenCode in **Settings → Connections**, as described in the [plugin guide](../plugins/orka/README.md#connect-opencode). Pi 1.6 or later gets them from one global extension, installed the same way from its own row ([Connect Pi](../plugins/orka/README.md#connect-pi)). Antigravity gets them from one global plugin, installed the same way ([Connect Antigravity](../plugins/orka/README.md#connect-antigravity)).

Storage starts fresh at `~/Library/Application Support/com.orka.v1/`. Older development caches and the old `workspace` database schema remain untouched. Accounts have separate SQLite caches; credentials live in macOS Keychain. Do not run the previous development sync agent alongside v1.

Developer worktrees can use isolated local state through the CLI. This is not exposed in the app.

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
repository, and location (**On this Mac**, **Only me** or **Shared with team**). Sessions also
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

OpenCode receives the same context through Orka's global OpenCode plugin. The
plugin attaches it to the prompt's message, and OpenCode then sends every turn's
context with each later model call. Orka therefore adds at most 16,000 bytes to
one OpenCode session: the bridge note and about three full sets of excerpts.
The budget stays spent after OpenCode compacts the session, even though
compaction drops the older context; the bridge can still answer task-specific
requests. Shared snapshots and imported copies of an OpenCode session leave
Orka's context out. OpenCode reports a session's end only when the session is
deleted, so Orka treats an OpenCode session as in use only while a turn runs, for
at most 30 minutes without hearing that the turn ended. If an Install or Update
reloads the plugin during a turn, OpenCode may not report that turn's end, and
the session counts as in use until those 30 minutes pass.

Pi receives the same context through Orka's global Pi extension, as one hidden
message after the prompt. Pi keeps that message in the session file and sends it
with every later request, so one Pi session also gets at most 16,000 bytes. A
shared Pi session includes that message and lists the memories Orka delivered
into it, so the service shows it only to people who can read those memories.
Orka keeps its record of what a Pi session received after the session ends, so
resuming it doesn't deliver the same context again. A Pi session counts as in use
while its Pi process runs; Pi doesn't report its end when it is interrupted or
crashes, so Orka checks the process instead. Pi runs started from another Pi,
such as subagents, get no context and don't count as separate sessions.

Antigravity receives the same context through Orka's global Antigravity plugin,
as a system message before the first model call of each turn. Antigravity keeps
those messages in the conversation and sends them with every later request, so
one conversation also gets at most 16,000 bytes. Antigravity starts no session
when a conversation is resumed in a new process, so a conversation Orka hasn't
delivered to yet first gets what a resumed session gets. Antigravity reports no
end, so Orka treats a conversation as in use only while a turn runs in a live
Antigravity process, for at most 30 minutes without hearing that the turn
stopped. Subagents get no context and don't count as separate sessions. A shared
Antigravity conversation lists the memories Orka delivered into it. Only the
`agy` CLI has been checked: the Antigravity app and IDE load the same plugin, but
how they run its hooks is unverified.

Codex summaries use their source thread identity, and summaries already represented
by accepted consolidated entries remain supporting evidence rather than separate
context. Existing source files and shared history are preserved. The generated
index contains a compact catalog instead of long rollout prefixes. Instruction
discovery excludes generated, runtime, backup and vendor folders and honors Git
ignore rules. Local instruction candidates from excluded sources are dismissed
with their contents retained; submitted requests are not changed.

- Skills include `SKILL.md`, scripts, references, binary assets, and executable flags. Orka materializes both `.agents/skills/<name>` and `.claude/skills/<name>`, tracks both copies, and merges changes from either. Package limits are 200 files, 1 MB per file, and 4 MB total. Symlinks and unsafe paths are rejected. Operating-system metadata is no part of a skill: Finder's `.DS_Store` and `Icon\r`, macOS's `._` files, anything in `__MACOSX/`, `.Spotlight-V100/`, `.Trashes/` or `.fseventsd/`, and Windows's and Linux's `Thumbs.db`, `ehthumbs.db`, `desktop.ini` and `.directory`. Orka never shares or installs it, also from a version that an older app shared with it, and a change to it is no change to the skill.
- In Skills, **Add skills** in the toolbar opens a popover under the button. It scans each assistant's own global skill folders, including nested skill folders: Codex's configured home (`CODEX_HOME`, otherwise `~/.codex`) under `skills`; Claude's configured home (`CLAUDE_CONFIG_DIR`, otherwise `~/.claude`) under `skills`; OpenCode's configuration folder (`opencode` inside an absolute `XDG_CONFIG_HOME`, otherwise inside `~/.config`) under `skills` and `skill`; Pi's agent folder (an absolute `PI_CODING_AGENT_DIR`, otherwise `~/.pi/agent`) under `skills`; and Antigravity's `~/.gemini/config/skills`, its IDE's legacy `~/.gemini/antigravity/skills`, and `~/.gemini/antigravity-cli/skills`, plus `~/.gemini/skills` when Antigravity's `agy` CLI is installed, because Gemini CLI uses that folder too. It also scans `~/.agents/skills`, which Codex, OpenCode, Pi, and Antigravity (app 2.36.0 and CLI 1.5.16 or later) all load. A skill there is shown for whichever of those four Orka finds installed on this Mac, and for Codex when it finds none. Antigravity counts when its `agy` CLI is found, and is assumed to be a current version. Its app and CLI load a skill in `~/.gemini/config/skills` over one with the same name in `~/.agents/skills`, so that shared copy is not shown for Antigravity. A skill's name is the `name` in its `SKILL.md`, or its folder name when that is missing. Folders that do not exist, or whose parent is a file, are skipped. Each row shows the assistants the skill belongs to. OpenCode, Pi, and Antigravity share a terminal icon. Search by name, tick one or more skills, and choose **Add N skills**. **Select all** applies to the current search; selections survive filtering. Pointing at or focusing a skill shows its description, file count, and path beside the popover, and names its assistants when any of them uses the terminal icon. The number of chats that used a skill is counted from Codex and Claude history. It is shown for skills that Codex or Claude loads, and for any other skill those chats used. Skills already in the project, or that cannot be read safely, are hidden until a search matches them; they then appear dimmed with the reason and cannot be selected. Every open reads the folders again. A batch scans once, waits for one workspace lock, and reports each result independently. Successful skills are installed and leave the list. A skill whose folder changed since the list was read stays selected with **Try again**; a failure that a retry cannot fix, such as a name already in the project, clears that selection and is explained in a toast. The popover cannot be closed while skills are being added. With more than one connected repository, **Add to repository** chooses the destination; changing it clears the selection and reads the folders again. Complete packages are copied into both project skill folders; global originals and existing project skills are preserved. If sync or another project operation is active, adding requests priority and waits up to five minutes instead of immediately failing. Sync yields between completed project scans, uploads, and resource updates, so the import can proceed without interrupting a write. A yielded sync resumes later and keeps its previous completed-sync status. Account, folder, and sharing settings are rechecked before copying; a wait timeout leaves files unchanged and can be retried. A connected project folder is required. With automatic Skills sharing enabled, imports queue automatically for publication, including projects with resource permissions. The server publishes directly when the user has permission; otherwise it creates an approval request only when suggestion permission allows it. The current server permissions are checked on upload, so cached publishing rights cannot bypass a later permission change. Offline work retries with the same saved request after restart. Choosing **Only when asked** pauses automatic uploads of queued imports. A confirmed upload marks the exact unchanged package as installed on its author’s Mac in the selected repository, including projects containing multiple repositories. After imports and incoming skill changes, Orka refreshes Codex’s skill catalogue using its app-server with `forceReload`. Refresh requests persist across restarts and failures appear in the project’s sync issues until a later retry succeeds; a refresh failure does not undo installation or repeat the cloud upload. Older Codex versions without this method retain filesystem discovery. Existing installed skills receive a one-time catalogue refresh after upgrading Orka. On teammates’ Macs, sync installs authorized shared skills and clean updates into both skill folders in the connected repository under either sharing choice. Existing local edits, conflicting copies, unsafe paths, and incomplete installations remain protected and appear as sync issues for resolution. Queued sharing does not appear as a manual candidate review. Permission and conflict failures stay visible in sync issues. Legacy projects continue to queue normal sync. Under **Only when asked**, additions stay on this Mac until explicitly shared. Local additions appear immediately in the main Skills tab, marked with a laptop icon for **On this Mac**, with readable package files. For imported global skills, the row description says **From your global skills** when pointed at or focused. The reader shows a **Global** badge. This local origin marker remains after sharing; earlier imports are recognized once by matching their package contents against a global skill, then cached without reading chat history. A fresh import of a previously deleted shared skill appears locally while the old shared deletion stays unchanged. They contribute to the sidebar count and are replaced by one shared row after publication. Rows and reader details distinguish **Sharing queued**, **Awaiting approval**, **Sharing paused**, and **Sharing blocked** from **On this Mac**. Sharing review remains separate from browsing.
- The main Skills tab lists skills in a table: name, repository, who shared it, and one status. A people icon marks a skill **Shared with team** and a laptop icon one **On this Mac**. When a skill is in several states the most urgent status shows. **Search** matches skill names. **Filter** narrows by status, the person who shared a skill, repository, and location; several options can be ticked in one category, each active category shows as a chip, and **Clear all** removes them. **Sort** orders by name (the default), status, repository, shared by, or last updated, in either direction. Search, filters, and sort last while the app is open. Every row has a more button with the same actions as a right-click.
- Plans include project Markdown files under `.codex/plans/` and `.claude/plans/`, plus Claude's project-relative `plansDirectory` from user, project, and local settings. Global native plan files are included only when a project session references them through provider metadata or tool inputs. Unreferenced global plans remain private. Codex proposals (`<proposed_plan>` and completed `Plan` events) and `update_plan` progress lists are extracted from complete session history, including paginated history. Claude `ExitPlanMode` inline plans are used when no referenced plan file is available. Each session keeps its latest proposal and progress list; prior revisions remain in shared snapshots.
- The Plans tab supports search, filters, formatted Markdown, revision diffs, editor access, links, and ZIP import/export. Plans are bounded to one non-executable UTF-8 Markdown file of at most 1 MB. Project plan files sync into the receiving Mac's project plan directory. Referenced global plans and session-derived plans sync into `.orka/plans/`, without changing native session history. Existing native plan files remain bound to their original paths on the source Mac. Edits to cached plans sync as ordinary text changes; unchanged session history does not revert those edits. A new native proposal or progress update produces a new revision. Rebuild the native app and deploy the updated API before using plans across Macs; older API versions reject the new resource kind visibly.
- This version reads plans that teammates share from Pi, OpenCode, and Antigravity, and does not create them. Those plans sync into `.orka/plans/` only, never into an assistant's own folders, and read, update, and delete like Claude Code and Codex plans. A plan from an assistant this version does not know stays readable in Orka without a local file or a sync issue, and its deletion still applies.
- Sessions use complete JSONL snapshots and local native-ID mappings. Services advertising `sessionLatestOnly: 1` retain the latest complete shared snapshot, including its conversation and inherited native history. Publishing an update supersedes its earlier shared version; session revision browsing and comparison are unavailable. Unresolved conflicts and pending reviews remain protected. Incomplete tails wait for a later scan. The translation layer recognizes Claude and Codex legacy/paginated structures independently of producer patch versions. One shared reader normalizes titles, conversations, and handoff transcripts while preserving original records, tool data, and metadata. See [session compatibility](session-compatibility.md) for the design, version matrix, native import strategies, and limits.

In a session, select **Transcript** to scroll through messages and tool records. More text loads as you scroll. If a read takes time, placeholder lines appear where the text will arrive. If a page fails to load, **Retry** keeps your place and reads that page again. If the session has changed, the reader opens the new version from the beginning. Use **Start** or **End** in the transcript header, or press Home or End while the transcript has focus. If the transcript exceeds the preview limit, use its download button to save the full ZIP. When previewing a conflict, **Download incoming version** saves the version on screen.

Native sessions above 128 MB appear in **Sessions** with the **Local transcript** status. For plain Codex, Claude Code, and Pi transcripts with self-contained history, Orka opens **Transcript** directly and reads the original file on this Mac as you scroll. Use **Share handoff link…** to share the reviewed conversation text within the browser handoff limits. Open compressed Codex transcripts and those with inherited history in Codex. The original stays on this Mac, and teammates can still open any earlier shared snapshot.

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

Use **Share handoff link** from a session’s menu to give someone a browser link. It works for Claude Code, Codex, Pi, OpenCode and Antigravity sessions; OpenCode and Antigravity links need an updated service and don’t include tool calls. Anyone with an unlisted link can view the handoff and download its contents until it expires or you revoke it. On eligible Orka Cloud projects, turn on **Restrict to project members** to require recipients to sign in with a current membership. On services that support attachments, Orka selects up to 50 eligible project skills by default. Use **Select all** or **Clear** in **Project skills**, or change individual selections before creating the link. The handoff prompt lists the selected skills, and **Download ZIP** includes their redacted `SKILL.md` and supporting text files under `skills/`. The archive is reference material.

Project/resource links require project membership after sign-in. Invites are owner-issued, single-use, and expire after 24 hours. ZIP bundles contain a manifest, hashed file blobs, and an exported transcript for sessions. Import verifies paths, hashes, sizes, and modes before queuing changes.

On an upgraded server with a public service URL, **Invite member** copies a browser link. Open it and click **Open Orka**, or paste it into **Join project** in the app. The app keeps the invite through sign-in and asks you to review sharing before joining. If it belongs to another service, explicitly switch and sign in there first. Previewing the link does not consume it. Older servers retain desktop links and raw tokens. See [browser project join](browser-project-join.md) for implementation and release checks.

## Sync

Open the sync status in the workspace header to see current activity at the top
of the Sync panel. Local checks show the project and file being checked without
estimating a percentage. Upload and apply batches show a progress bar and completed
item count when their total is known; counts apply to the current phase. Connecting,
pulling updates, and other work without a known total show activity text instead.
This block updates while the panel is open, stays in place above the lists as they
scroll, and shows the result when the pass ends. The header shows **Syncing…** during
active work, so you can close and reopen the panel without losing progress.

**Needs you** groups notifications by project. Projects with missing source
folders appear first, with **Reconnect** at the top of their lists. A project
with more than three notifications starts collapsed. Select any project heading
to show or hide all of its notifications. The heading shows the project's count
even when collapsed.

A resource with a failed upload, local edits, and an incoming update appears
once, with its related details kept together. The attention count includes
requests awaiting your decision. Your submissions awaiting a reviewer appear
under **Up next**. Completed request decisions and session-copy notices remain
available in history. Upload retries apply to the selected project. A version
conflict still needs review against the current shared version.

**Recent** lists the latest upload of up to 20 items, newest first, with what
the service did with it and when: for example kept, merged with a teammate’s
edit, waiting on the team, or refused and why. While an item still needs your
choice in **Needs you**, its Recent row says so and has the same button. Recent
appears when the service records upload decisions, and it has no count.

The panel opens on **Needs you** when anything needs you, otherwise on **Up
next** when anything is waiting, and otherwise on **Recent** if it lists
anything. It stays on that tab while it’s open: a list that fills in the
meantime shows its count on its tab instead.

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

A single launchd agent runs at login and after the window closes. The UI communicates through SQLite commands/status; it never starts its own sync loop. A file lock prevents a second daemon.

Default interval: 5 minutes, adjustable from 1 to 1440 minutes. A profile on 15 minutes, the former default, moves to 5 minutes once, and Settings says so until you pick and save an interval, 5 minutes included. Startup, Sync now, and retries after reconnect also trigger checks. The daemon scans and persists local changes before contacting the service, uploads immutable retry IDs, pulls a project cursor feed, and atomically materializes accepted revisions. Failures use bounded retry backoff; terminal rejections remain visible. Missing or replaced roots, unreadable directories, and incomplete scans cannot cause deletions.

While it runs, the daemon also sends a heartbeat to a service that advertises `syncHeartbeat: 1`, about once a minute or as often as the service asks, also while a long sync runs or waits for another profile's sync to finish. The heartbeat lists the projects this Mac syncs and how far each has pulled. The answer names projects with changes this Mac hasn't pulled, which sync right away unless a sync of the project already waits or someone stopped one less than a sync interval ago, 5 minutes by default, and projects the account joined that this Mac doesn't know, which refresh the project list. So a project that teammates keep changing syncs about once a minute, not once an interval. Such syncs go ahead of timed syncs, but once a timed sync has waited a minute, it lines up with them as if asked for at that moment, so steady changes can't hold timed syncs back. Every sixth sync of a project reads all its files again rather than trusting the last scan, so such a project does that about every six minutes. The answer also hands out sync requests, such as an assistant's Hosted MCP `sync`. A request syncs only its projects. Like Sync now, it goes ahead of timed syncs, but Sync now also refreshes the project list and syncs every project. Once they finish, a heartbeat reports right away, at most every 10 seconds, whether the request synced or failed, and which requested projects this Mac doesn't sync. A folder newly connected on this Mac waits three minutes before its first sync, so a request for its project stays open until that sync runs. A request for a project the account just joined refreshes the project list first, then syncs the project, and fails with the refresh's error when the refresh fails. A request for a full sync gets the sync the settings choose, and the report says so. The heartbeat also reports the syncs the daemon finished since the last heartbeat the service took, so the account's sync status shows the latest. As in a headless sync's report, a request or a sync fails when a project's sync failed or left the project with errors, and the report gives the first error. An upload the service refused counts until it's retried or discarded, and an edit waiting for someone's review doesn't count. A failure lasts, across heartbeats and restarts, until a later sync of its project works, and being offline or the service being unavailable until any later sync works. A 408 or 429 answer counts as the project's own failure, and holds back only that project's syncs. A request that times out on this Mac counts as being offline. A heartbeat also goes while another process holds the profile's database, and what it couldn't record goes with a later one. Presence is unchanged. A service without `syncHeartbeat` gets presence only, and is asked again every 10 minutes, so it gets heartbeats once it advertises them, without a restart.

Memory uses three-way line diffs: additions and uncontested deletions apply directly, while replacements and overlapping edits use JEV with the existing, proposed and base text as context. JEV can retain the current text, accept the update or keep both. Missing keys, provider outages and uncertain decisions preserve the local edit, cached content and original queued request for retry. A recognized memory-consolidation failure pauses that resource while independent uploads and downloads continue. The app stays connected and shows the pending request under Failed uploads; the background agent retries it with bounded backoff. Upload batches rotate through the queue so a backlog of more than 100 pending memories cannot permanently block later changes. General service, authentication and network failures still stop the pass. The service needs a server-side `JEV_API_KEY`; the desktop never receives it.

Legacy projects retain three-way line merging for plans and skill files. Governed
instructions, skills and plans reject stale publication bases. Authorized shared
skills install and update automatically. Changed instructions require explicit
local installation review. Snapshots and tombstones remain available for history
and retries. Orka leaves Git commits to you.

File errors are isolated to the affected item. Unreadable or unsafe skills, stale bindings, missing or corrupt cached uploads, failed downloads, and invalid memory entries remain visible for retry while independent work continues. An unavailable or replaced project folder pauses that project's filesystem work without stopping other projects. Download metadata is saved before blobs are fetched, so missing blobs retry after a restart even when the feed cursor has advanced. Verified source or downloaded bytes repair corrupt cache entries. Queued edits, local files, installation recovery records, and existing path and permission checks are preserved.

The repair engine runs before connecting to the service. It reconnects verified completed imports to native histories that moved into the archive, acknowledges deletions that are already complete, and preserves archived status. Archiving or unarchiving an unchanged teammate session does not publish a new owned copy. Changed local history, active edits, conflicts, queued requests, incomplete installs, and changed project roots retain their protections. Missing upload-cache bytes are fetched from an authorized cloud copy and verified before the original request is retried; unavailable bytes are never replaced with empty or newer content. For a single foreground repair-and-sync pass, run the app executable with `--orka-sync`; it uses the selected account/service and the same workspace lock as the daemon.

Sessions never line-merge. Incoming updates/deletions stay staged while a session is open. Stop is a turn boundary, not a close signal. Conflicts are visible to members; the session owner can choose Keep or Override, and a candidate owner can preserve their candidate as a copy. Resolution checks the current revision; simultaneous choices receive a refresh error instead of silently overwriting each other.

### Headless sync

On a computer with the Orka app installed, thencee syncs through the app rather than writing files itself. It runs the app executable with flags:

```
--orka-sync [--json] [--expect-account <uuid>] [--expect-service <url>] [--project <uuid>] [--wait <seconds>]
```

- `--expect-account` and `--expect-service` name the account and service the sync is for. Orka compares them with its selected account and service before it takes a lock or writes anything. It compares service URLs with the scheme and host in lowercase, without a default port or trailing slash, as thencee writes them.
- `--project` syncs one project the way Orka's own project sync does. It refreshes the project list first, so it finds a project joined since the last full sync. Then it checks the project's files for changes, sends its uploads and pulls its updates. Like the plugin's project sync, it records the project's own sync status, not the account's.
- `--wait` sets how long to wait for other syncs and project operations, in all: 0 to 3600 seconds, 300 by default. The time the sync itself takes doesn't count.
- `--json` prints one line on stdout: `{"ok":true,"account","service","projects":[{"id","name","pulled","pushed","conflicts","errors","held","heldEdits","waitingForFirstPull"}],"durationMs"}`, or `{"ok":false,"error":{"code","message"}}`. A mismatch also gives `appAccount` or `appService`, and `expected`. Service URLs print in the form Orka compares. For each project, `pulled` counts the updates the pull brought and applied, and `pushed` the uploads the service answered, including any that wait for an approval or a review. An upload dropped before it was sent isn't pushed. A project's `errors` include each upload the service refused, in every sync until the upload is retried or discarded. An edit waiting for someone's review isn't an error. A project lists `held` only when a skill update waits for approval of its scripts: each entry gives the skill's `resourceId`, `title` and `revision`, its `scripts` and their `fingerprint`. It lists `heldEdits` only when the sync holds local edits of team items for review instead of sending them, such as an edited copy of a team skill or edited team instructions: each entry gives the item's `resourceId`, `kind` and `logicalPath`. It has `"waitingForFirstPull":true` only for a governed project that Orka hasn't pulled yet. Until the project's first complete pull, a sync only checks its folders, and the sync that pulls it shares its edits.

| Exit | Meaning                                                                                         | `error.code`                           |
| ---- | ----------------------------------------------------------------------------------------------- | -------------------------------------- |
| 0    | The sync ran. A project that didn't fully sync names why in its `errors`                        |                                        |
| 1    | The sync failed, or Orka refused to start this version                                          | `sync_failed`, `launch_refused`        |
| 2    | Unknown or invalid flags                                                                        | `usage`                                |
| 3    | No account is signed in, or the service signed it out                                           | `not_signed_in`                        |
| 4    | Another account or service is selected                                                          | `account_mismatch`, `service_mismatch` |
| 5    | An update is installing                                                                         | `update_in_progress`                   |
| 6    | Another sync or project operation outlasted `--wait`, or session storage maintenance is running | `busy`                                 |

Orka refuses to start a version that was withdrawn or that crashed twice in ten minutes. With flags, that exits 1 with `launch_refused`: open Orka to update or recover it. Exit 5 is only for an update that is installing. Orka checks for one after it refuses to start, so an update that starts or finishes in between can swap exits 1 and 5; the next run gives the right one. A sync that is waiting for another one also stops with exit 5 when an update starts, so the update can replace the app.

After a pass that ran, Orka sends one `POST /v2/sync/report` to a service that advertises `syncHeartbeat: 1`, so the account's sync status shows the run. The run counts as failed when the pass failed or left a project with errors, and the report gives the first error. For each project, it counts the pulled updates as `written` and the items with an error as `failed`. A failed report doesn't change the exit code. A bare `--orka-sync` runs as before, without these checks or the report.

`--orka-version` prints `{"syncContract":2,"version":"<app version>"}`. thencee checks the contract before it delegates, because an older app ignores the flags and syncs without the account check. Older apps don't know `--orka-version` either, and start with their window; on macOS, `CFBundleShortVersionString` in the app's `Info.plist` gives the version without starting the app. Neither command opens a window.

A packaged app records its executable's path in `plugin-bridge`, in the profile's data folder: `~/Library/Application Support/com.orka.v1` on macOS, `~/.local/share/com.orka.v1` (or under `$XDG_DATA_HOME`) on Linux, and `%LOCALAPPDATA%\com.orka.v1` on Windows. A named profile's record is in `profiles/<name>` there. The record is on every platform so thencee can find the app to run. The plugin reads it only on macOS.

## Services and verification

Use Orka Cloud or your own [Docker Compose server](../server/README.md). The public repository includes the server source and deployment tools; see [hosting and authentication](hosting-and-auth.md).

Desktop checks are `bun lint`, `bun check`, `bun test` and `bun run test:ui`. The browser suite uses fixtures. Native service integration and two-Mac acceptance remain separate release checks.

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

## Only me items

Each item you save to the service has an audience: your team, or **Only me**.
On a service that offers Only me saves, right-click one of your items the team
doesn't have and choose **Save as Only me…**. Review the snapshot and confirm
the save. Only you and cloud connections you authorize can read the copy, and
the Library marks the item **Only me**. For an item the team already has, the
menu offers **Save a private copy…** instead. The team's item stays as it is.
An item you saved as Only me isn't shared automatically, even when its project
shares that category automatically. On a service that keeps Only me items in
projects, your other Macs hold it back too once they learn about the save. They
check when they sync, at most once every 15 minutes. Until then, another Mac
with the same item, such as a plan in the same repository, can still share it,
and a share that Mac already queued still goes out. An item already waiting to
be shared, such as a memory that sync has queued or a suggestion waiting for
the Owner's approval, can't be saved as Only me. Save a private copy once the
team has it.

An Only me item belongs to your account. A service that keeps Only me items in
projects files each item under the project you saved it from. You keep the item
if you leave that project. In the signed-in Dashboard, your Only me items
appear in the Library, where you can open and remove them.

On such a service, your Only me memories and skills follow you to every Mac
signed in to your account, for the projects that Mac has. Orka checks for them
when it syncs, at most once every 15 minutes, and at the next sync after you
connect or disconnect a folder. A memory joins the context that
hooks add to your prompts in its project, marked **Only me**. Only those
prompts get it: when an assistant asks Orka for context itself, its session
keeps the answer, so the answer holds your team's knowledge alone. A session
you share or save leaves out what hooks added. A reply in which the assistant
quotes an Only me memory stays, though, and reading a session before you share
it doesn't cover a session shared automatically or the turns it gets later. In
a project where you use Only me memories, keep Sessions on **Only when asked**
under **Settings → General → Sharing**: Orka then shares a session, and its
later turns, only when you ask. To keep Only me memories out of your prompts
altogether, turn off **Allow read-only access via MCP** under **Settings →
Connections**. Orka doesn't write the memory into your repository or your
assistants' memory files. A skill
installs into the repository you saved it from, if that Mac has it connected, in
`.agents/skills` and `.claude/skills`, and Git ignores the copy so it isn't
committed by accident. A folder that becomes a repository later, or whose
repository is made again, gets that rule at Orka's next full sync, within one
sync interval while you're signed in, even if Orka can't reach the service.
Where Orka can't add that rule, such as a folder inside
a home folder kept in Git, the skill arrives only if Git already ignores it. It
stays in that checkout: Orka doesn't copy it into the repository's linked
worktrees. Orka can't approve scripts in Only me skills yet, so a version with
scripts that Mac hasn't run before isn't installed there, and the version
installed before stays. The Sync panel notes such a skill under **Up next**; it
isn't a sync issue. A skill that didn't arrive is listed under **Needs you**,
with the reason.

The team wins. Orka delivers no item the team holds, no skill to a folder a
Team skill uses, and nothing to a folder Orka didn't install, such as the
original skill on the Mac you saved it from. A Team skill replaces a delivered
copy you haven't changed. Delivered items leave when you remove them, while
**Allow read-only access via MCP** is off, and when you sign out or another
account signs in on that Mac. Orka removes only skill copies you haven't
changed; a changed copy stays. So does a copy Git tracks, as when a pull brings
the same skill into the repository: Orka leaves it to the repository. If Git
tracks only some of its files, Orka first removes the others, which it
delivered, or keeps the whole copy held back if it no longer matches what Orka
delivered, as when you added a file to it. Another account never receives your
items.

Orka records the skill copies it delivers to a folder where Git never carries
the record: in the checkout's Git folder, or in `.orka/only-me` in a folder
outside Git. When such a folder becomes a repository, the record moves into its
Git folder at Orka's next full sync, and Orka reads both until then. A
repository made inside another, or made again, has no record until then, so
another profile on that Mac could share a copy there in the meantime. Every
account and Orka profile on that Mac, including thencee's engine, reads that
record, so
none of them shares a delivered copy with its team automatically or saves it as
its own Only me item, changed or not. Someone who can open that folder can still
share a copy on purpose. If Orka can't read that record, it holds back every
skill in the folder, lists them under **Needs you** with where the record is,
and leaves the record as it is. A checkout whose Git folder is gone, such as a
linked worktree whose repository was deleted or moved, keeps its record out of
reach. Orka then holds back its skills only where something shows copies went
there: a record still on disk, from before the folder was a repository or in a
Git folder Git can't use, or, for the profile that delivered them, its list of
what it delivered, below. Until you repair or remove the checkout, for example
with `git worktree repair`, other profiles on that Mac could share a copy whose
record went with the Git folder. Orka removes or
updates a copy only when its own list of what it delivered, kept with its other
data on that Mac, names it. That list names each copy by its folder's full
path, so the copies in a folder you move or rename stay, still held back from
your team, and Orka no longer updates or removes them; delete them, and the
skill arrives there again with its next change. If that list is damaged or
lost, the copies stay, held back from your team while their record can be read,
and Orka stops updating them. Delete such a skill's folders to have it delivered
again.

Saving as Only me does not publish to any team project. Choose
**Share with team…** to publish an item under the project's sharing policy. A
shared item stays with the team. When the team then holds the same content as
your Only me copy, the service removes the copy, so you see one item. For a
session, the team's copy must hold every turn of your copy, with the tool
calls your copy saved; it may also continue past it. A copy you edited since, a
session copy whose saved tool calls the team's copy doesn't match, and the
transcript of a session shared through a review, stay until you remove them.
So does the Only me copy of a shared memory.

The project Owner can turn off **Allow Only me saves** under
**Settings → Permissions**. Members then can't make new Only me saves in that
project, and Save all skips it. Items already saved stay with their authors.
An Orka version from before this setting can still save a new item there,
because it doesn't tell the service which project the item came from. The
service refuses its updates to an item this version has filed under the
project.

On a service that offers automatic Only me saving, Orka shows a one-time notice
before it saves anything automatically. Choose **Save automatically** to save
unshared sessions, skills, and memories from connected projects every 15 minutes.
Automatic session copies contain the readable conversation. You can pause
automatic saving under **Settings → Connections**. Orka skips projects whose
Owner turned Only me saving off and keeps manually saved copies.

In **Settings → Connections**, open **Save all as Only me** to make a one-time
copy of your items the team doesn't have, from connected projects. The bulk
save keeps existing Only me copies and skips items waiting to be shared, skills
Orka installed from Only me items, and projects where the Owner turned Only me
saves off. **Allow read-only access via MCP** applies to all your Only
me items. Each agent still needs your approval before it can read them.

A new Only me session copy stores the readable conversation in a compressed
format. To include tool calls and results for a specific session, turn on the
option in its preview. Copies of OpenCode and Antigravity sessions never include
tool calls, so their preview doesn't offer the option. They need an updated
service, and **Save all as Only me** skips them on an older one. Under
**Settings → Profile**, change the default for future cloud copies on your
account. This preference also applies to team shares on services that offer
compact team sessions. Manually saved copies keep their saved contents until you
explicitly update or remove them.

Cloud connections need separate authorization to read your Only me items. A
saved transcript can give a cloud agent context in a new session. Original
native sessions remain available through the existing desktop open and resume
flows.

## Right-click item actions

Right-click a resource, project option, member or source folder to see actions
for that item. Resource collection and Recent Updates rows also provide an **…**
button. Available options depend on the item's local/shared state, connection and
permissions. See [item actions](context-menus.md) for snapshot sharing, reviewed
shared deletion and keyboard access.
