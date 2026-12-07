# Session translation and compatibility

## Problem and implementation plan

Orka previously treated CLI patch versions as file formats. It rejected usable Codex `0.155.0-alpha.9.2` and Claude `2.1.277`, `2.1.278`, and `2.1.284` transcripts found on the development machine. Native writes also required exact CLI and app-server versions, and the importer assumed every Codex server exposed pagination, project registration, naming, and unsubscribe methods. Separate title, conversation, and handoff readers disagreed about message shapes.

The implementation follows four boundaries:

1. **Decode by structure.** `session_translation.rs` identifies Claude JSONL and Codex legacy/paginated JSONL from their metadata and validates identity and framing. Producer version strings remain provenance; they are not compatibility gates. Unknown history modes, corrupt records, mixed Claude identities, and invalid lineage still fail visibly.
2. **Normalize for reading.** Shared message adapters feed titles, paged conversations, exports, and cross-tool handoffs. They accept Claude messages with inferred roles, Codex response items, completed message items, and legacy message events. Mirrored representations are deduplicated within turn boundaries; repeated turns remain. Tools, agent-to-agent records, and unknown content blocks remain in the full transcript. The readable conversation omits those records and setup/analysis context.
3. **Translate on native import.** Source snapshots remain unchanged. Known execution coordinates are remapped in the receiving copy. Claude keeps message UUIDs, parent links, tool IDs, content, and version provenance. Codex keeps its validated inherited prefix, response payloads, compaction, and retained metadata while remapping session references and execution folders.
4. **Negotiate the receiving server.** Codex initialization establishes the configured native home, rather than matching a user-agent version. A direct child explicitly receives `CODEX_HOME`; an older direct server may omit the home response, but a proxy must prove its home. Standard `app-server` stdio startup works without the newer `--stdio` flag. Version commands are bounded to ten seconds.

## Pi session discovery and sharing

Orka lists Pi's version 2 and 3 JSONL sessions with standard UUIDs in the private
Sessions collection for their recorded working directory. It scans
`~/.pi/agent/sessions` by default. Set `PI_CODING_AGENT_DIR` in Orka's environment
for a different Pi agent directory, or `PI_CODING_AGENT_SESSION_DIR` to override
its `sessions` subdirectory. Orka expands a leading `~` in both paths. It does
not read Pi's `sessionDir` setting or per-invocation `--session-dir` flags; set
the session-directory override to scan those locations. Custom non-UUID
`--session-id` values are not discovered.

The reader follows the last complete entry's branch and omits tool and setup
records. Snapshots retain all complete branches and apply Orka's existing
secret redaction. Discovery does not modify Pi files or enable sharing.
Deleting a shared Pi snapshot removes only the shared history entry. The Pi
session stays readable and private on the Mac that owns it.

In the desktop Share with team dialog, review the number of saved entries and
the number outside the current branch. Sharing the complete Pi session includes
tool records and reasoning omitted from the reader. Check **Include the complete
Pi session** to send that frozen snapshot to project members with access. A fresh
preview requires a new confirmation. For a text-only handoff of the readable
conversation, use **Copy session prompt** in the session menu.

The connector's `preview_share` returns the same entry counts. With the user's
consent to the complete tree, `share_selected` requires that preview's token in
both `previewToken` and `acknowledgedPiPreviewToken`. This applies to new Pi
submissions from either interface. Already queued snapshots keep their frozen
contents. See [selected sharing](selective-sharing.md) for approval routing on upgrade.

The uploader checks for `piSessions: 1` before transferring any files. An older service leaves the
selected snapshot queued locally. Deploy the compatible API and upgrade
recipient desktops before sharing Pi sessions in a project. A pre-Pi desktop
can fetch the readable conversation through its connector with the resource ID,
but its local session sync can report `Unknown tool`. Updated desktops cache
incoming Pi snapshots for reading and export without installing them into Pi.
**Open in Pi** opens a session in an installed Terminal, Warp, or iTerm2. Your
own Pi session on this Mac resumes its original file. A teammate's session opens
a private local copy in the Orka profile, with a new session ID and the
connected checkout as its working directory; reopening reuses that copy. Choose
**Fork and open in Pi** to make another copy. If there is a readable local
session or private copy, the fork includes its later turns. If the local file is
missing or unreadable, the fork uses the stored, redacted snapshot instead.
If the shared session is deleted or becomes inaccessible in an active project,
your copies stay available as local-only sessions. If you lose project membership,
you can recover your copies through project export. Disconnecting the folder
keeps copies so they reappear when you reconnect it. Orka does not launch a model turn
or change a teammate's session. Orka blocks a second Orka launch of the same
file. It cannot reliably detect Pi processes started outside Orka. If Pi uses
Node.js, make sure `node` is on the PATH available to Orka; shell-only version
manager setup may not be available to a Mac app launched from Finder.
Automatic Pi sharing and cross-provider launch to or from Pi are not included.

## OpenCode session discovery and sharing

OpenCode stores sessions in its own database. Orka reads them only through
OpenCode's `session list` and `session export` commands, run with
`--standalone` so Orka never starts or reuses OpenCode's background service.
Orka finds `opencode` in `~/.opencode/bin`, the usual install folders and
`PATH`. It runs the list again only when `opencode.db` or its write-ahead log
changes (under `XDG_DATA_HOME`, or `~/.local/share/opencode`). It exports again
only when the session's `updated` time changes. Each export is saved
as a private JSONL mirror in the Orka profile (`opencode-sessions/<id>.jsonl`,
mode 0600). The mirror has a header with the session ID, directory and exported
info, then one record per exported message. Orka never writes OpenCode's data.

Top-level sessions whose directory belongs to a connected folder or one of its
worktrees appear in the private Sessions collection. The reader shows your
prompts and assistant text. Goal and compaction prompts that OpenCode writes,
system prompts, reasoning and tool records stay in the snapshot but are not
shown. Snapshots apply Orka's usual secret redaction. If OpenCode can't list
sessions, Orka keeps the sessions it already found. A session OpenCode no longer
lists leaves the private collection. Its shared snapshot stays until someone
deletes it, and deleting a shared OpenCode snapshot leaves the session in
OpenCode untouched.

Share one OpenCode session through the existing snapshot preview. The uploader
checks for `openCodeSessions: 1`, and an older service leaves the snapshot queued
on the Mac. Deploy the compatible API and upgrade recipient desktops before
sharing OpenCode sessions in a project: an older desktop can read the
conversation through its connector, but its session sync can report
`Unknown tool`. Updated desktops keep incoming OpenCode snapshots for reading,
export and handoffs without installing them into OpenCode. Automatic sharing is
not included.

**Open in OpenCode** opens a session in an installed Terminal, Warp, or iTerm2
with `opencode --session <id>`, using the `XDG_DATA_HOME` Orka reads from. Your
own session resumes in OpenCode from the folder it started in. A teammate's
session, or **Fork and open in OpenCode**, imports a new copy with
`opencode session import --directory <checkout>`. OpenCode keeps imported IDs
and rejects duplicates, so each copy gets a new session ID and new message IDs.
Message order and content stay the same, and the copy starts in the connected
checkout. Reopening reuses that copy. A fork of your own session copies your
latest local export, and other forks use the stored, redacted snapshot. Orka
doesn't start a model turn or change the original session. OpenCode lets several
clients share one session, so Orka doesn't block a second launch. OpenCode
sessions open only in OpenCode, and Codex or Claude sessions don't open in
OpenCode. A compact OpenCode snapshot can start a new Codex or Claude
conversation from its transcript.

## Antigravity conversation discovery and sharing

The Antigravity app, CLI and IDE keep their data in `~/.gemini/antigravity`,
`~/.gemini/antigravity-cli` and `~/.gemini/antigravity-ide`. Each folder has a
`conversation_summaries.db` index and one SQLite file per conversation in
`conversations/<id>.db`, whose steps are protobuf messages. Orka reads a
private copy of each database and its write-ahead log to leave the provider
files and directory untouched. The indexes can disagree about which surface
owns a conversation, so Orka uses the folder that holds its step file.

Orka decodes only the steps it understands: your inputs, Antigravity's replies
and reasoning, and tool calls with their arguments. Checkpoints, browser state,
file previews and other steps are skipped. Each conversation is saved as a
private JSONL mirror in the Orka profile
(`antigravity-conversations/<id>.jsonl`, mode 0600): a header with the
conversation ID, workspace, surface and title, then one record per decoded step.
Orka decodes a conversation again only when its step file or write-ahead log
changes.

Top-level conversations whose first workspace belongs to a connected folder or
one of its worktrees appear in the private Sessions collection. Conversations
without a workspace, and subagent conversations, are not listed. The reader
shows your inputs and Antigravity's replies; reasoning and tool calls stay in
the snapshot and in exported transcripts. Snapshots apply Orka's usual secret
redaction. If an index can't be read, Orka keeps the conversations it already
found. A conversation Antigravity no longer lists leaves the private collection;
its shared snapshot stays until someone deletes it, and deleting it leaves the
conversation in Antigravity untouched.

Share one conversation through the existing snapshot preview. The uploader
checks for `antigravitySessions: 1`, and an older service leaves the snapshot
queued on the Mac. As with OpenCode, upgrade recipient desktops before sharing:
an older desktop's session sync can report `Unknown tool`. Automatic sharing is
not included.

Antigravity has no way to import a conversation, so Orka never resumes or forks
one. **Start in Antigravity** continues a conversation, yours or a teammate's,
as a new Antigravity CLI conversation in Terminal, Warp or iTerm2. Orka writes
the readable conversation to a private Markdown handoff in the checkout
(`.orka/handoffs/`, mode 0600) and runs `agy --prompt-interactive` with a short
prompt that points at that file. Continuing again with unchanged context reuses
the same file. The handoff remains in the checkout after a launch request,
a cancellation, or a launch error. You can remove it once the CLI has read it
and you no longer need it. Orka reports the launch request. Check the terminal
for CLI startup or errors. Orka finds `agy` in `~/.local/bin`, the usual install
folders and `PATH`, and requires a version whose help lists
`--prompt-interactive`. The
Antigravity app has no documented way to start a conversation with a prompt, so
the app isn't offered. Antigravity conversations continue only in Antigravity,
and Codex or Claude sessions don't continue in Antigravity.

## Codex multi-agent rollout replacements

Codex can enter multi-agent v2 by writing a replacement rollout with the same
thread ID and ordinals starting at zero. Local discovery resolves these files
against the newest numeric `state_*.sqlite` index in the configured Codex home.
The lookup opens that index read-only and accepts only a matching native history
candidate with the same session and folder identity. It never starts Codex's app
server or changes an existing rollout.

Compressed histories and archived current rollouts retain their native state.
Codex can compress a rollout after recording its path, so the index may still
name the original `.jsonl` file. When that file is gone, discovery uses its
`.jsonl.zst` copy and applies the same identity checks.
Normal segmented histories, including legacy segments inherited by a v2
continuation, still use exact inherited byte and ordinal boundaries. If the
index is unavailable, unfamiliar, or cannot identify a safe replacement,
conflicting histories remain preserved and discovery reports the problem.
Repeated identical discovery warnings appear once; distinct failures remain
visible, and a successful local refresh clears resolved warnings. When earlier
items are still listed, the warning above them says **Couldn’t refresh** with
**Try again** only when the latest refresh failed. A refresh that completes but
cannot read some items shows **Some local … couldn’t be checked** with **Check
again**.

## Native import strategies

### Latest shared session snapshots

Services advertising `sessionLatestOnly: 1` retain the latest complete shared
session snapshot. That snapshot includes the full conversation, original native
records, and any inherited lineage needed to resume or export it. Publishing a
newer snapshot supersedes the earlier shared version; session revision browsing
and comparison are unavailable. Memories, skills, plans, and ENV history keep
their existing behavior. Unresolved session conflicts and pending reviews remain
protected until resolved.

The explicit Create copy action freezes the selected cached snapshot, even when
that session has no native binding. When a teammate's session is continued locally,
the desktop freezes the exact cached source snapshot in its durable copy request
and uploads those source files before promoting the continuation to an owned
session. A newer remote snapshot
does not substitute a different conversation. The final request body is saved
before its first send, so an uncertain retry keeps the same identity across
service upgrades. An older queued request whose source revision is no longer
available is replaced only after the service confirms that failure, using a new
request ID and the matching retained local selection. The selected source remains
durable when an older service needs the legacy wire body. Manual copies leave
existing native bindings intact. Missing or changed cached sources remain queued
for review instead of being replaced with the latest. Source removal and
permission refresh preserve unsent selections as private drafts.

Older services receive the existing copy contract. Upgrade the service before
the desktop and enable storage cleanup only after the compatible server/client
paths have been validated. Existing native conversations, local drafts, resume,
handoff, forks, and full-session ZIP exports remain available.

Incoming Codex and Claude session snapshots are stored in Orka's cache. Sync
leaves native project and session history alone when receiving new or updated
snapshots. Synced sessions remain readable and exportable in Orka. An explicit
same-provider Open creates a local native copy from the cached history when
needed. Later opens reuse that copy. Forks received from another Mac remain
cached until opened locally.

Existing native sessions are preserved. Incoming revisions remain available in
Orka without replacing those sessions or creating additional native conversations.
Copies imported by earlier versions remain in place. Desktop, the
`--orka-open-session` CLI command, and the desktop connector's `open_session`
tool use the same launch flow. No backend, protocol, or database migration is
needed in either hosting mode.

| Source          | Receiver                                      | Translation                                                                                                                                                  |
| --------------- | --------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------ |
| Claude JSONL    | Claude CLI                                    | New session identity in the native project directory; message graph and content retained.                                                                    |
| Codex legacy    | Codex app server                              | Remap execution coordinates, then native fork and registration.                                                                                              |
| Codex paginated | Server with `thread/turns/list`               | Flatten the exact inherited prefix into an independent paginated rollout, rebuild ordinals, and register without starting a turn.                            |
| Codex paginated | Server explicitly lacking `thread/turns/list` | Flatten into independent legacy framing and use the native fork path. Source pagination and metadata remain in the shared snapshot.                          |
| Claude ↔ Codex  | Other provider                                | Export a normalized Markdown transcript and open the existing new-session composer workflow. This transfers context, not provider-internal executable state. |

Pagination detection makes a read-only request for an absent thread. Only an explicit unsupported-method response selects the legacy adapter. Recognized missing-thread responses establish method support; other failures remain errors. Unsupported project registration, metadata updates, naming, or unsubscribe methods are optional enhancements. Permission errors, invalid parameters, timeouts, and malformed RPC responses are never treated as missing capabilities.

Both importers persist identities before writing. Retrying reuses the same identity; edited or active partial imports are preserved and block replacement. Codex persists its import strategy so a CLI change cannot reinterpret files already staged by a previous attempt. Imported native history is validated before replacing the old binding. No import submits a model turn.

## Preservation and scope

- Complete JSONL records are the lossless snapshot representation. There is no cloud protocol or database schema migration. Existing resources and bundles remain readable.
- Indexing never rewrites native source files. Incomplete live tails wait for a later scan.
- Snapshot ancestry still enforces byte/ordinal boundaries, project scope, cycle detection, file limits, and complete inherited history. Unknown nested ordinal references prevent unsafe rebasing.
- Execution-folder changes apply to metadata, turn contexts, thread settings, and known world-state cwd fields. Paths inside historical messages and tool input/output are unchanged.
- Unknown content remains raw JSON in the full exported transcript. A native receiver may not understand a future provider feature; format-based acceptance is not a promise of universal forward compatibility.
- Claude Desktop automatic sidebar registration and physical two-Mac UI behavior remain release checks. Claude's existing desktop resume command still requires a CLI with desktop support.

## Open session destinations

The session reader has one split button and four destination choices: Codex Desktop, Claude Desktop's Code tab, Codex CLI, and Claude Code CLI. A shared terminal selector offers installed Terminal, Warp, and iTerm2 hosts in that priority order. Choosing a terminal there saves it for the account on this Mac (`set_session_terminal`); the saved terminal is listed first and becomes the default for every session. Uninstalled apps and CLIs are hidden; installed destinations with missing prerequisites remain disabled with a reason. Local AppKit icons have source/terminal fallbacks.

Read-only `session_launch_options` returns `isDefault` and `mode` (`fork`, `resume`, or `handoff`) alongside the existing tool/destination fields. The native layer reads original surface metadata from the shared snapshot rather than the imported native copy. Codex desktop originators take precedence over generic `source` values; CLI source metadata and Claude's `cli`/`local-agent` entrypoints distinguish the original surface. Unknown origins prefer the provider's desktop. Fallback order is original surface, same provider's other surface, other provider's equivalent surface, then its remaining surface. Explicit destination choices do not persist a new default; only the terminal selector's choice is saved.

`resume_session` retains its optional `destination` enum (`desktop`, `terminal`, `warp`, `iterm2`) and legacy desktop default. A first same-provider continuation creates a retained local native fork from complete cached history. Later opens of the source reuse its latest local fork, and opening a fork resumes that exact native session. The separate Fork and open menu action (`resume_session` with optional `fork: true`) creates another child. Missing native fork files produce an explicit recovery choice; failed or uncertain launch attempts preserve the prepared fork and never create another implicitly. Teammate sessions retain the private-copy safeguard.

Sessions forked directly in Codex or Claude Code also appear beneath their
parent when both local histories identify the same connected source and owner.
Orka uses the provider's explicit fork metadata as a local display detail. A
fork with unavailable or ambiguous lineage appears as a standalone session.
For a Claude Code `--fork-session` transcript, the last inherited reply can
identify the closest recorded ancestor through its fork marker or request origin.

Forks appear immediately in the session table before publication, as flat rows with a fork marker after the title. A fork's preview names its parent and a parent's preview counts its forks; the **Type** filter shows forks or originals. Returning from the reader restores focus to the row. The existing logical-path namespace carries lineage as `<tool>/forks/<parent-resource-id>/<surface>/<native-id>`, so grouping survives sharing and ZIP export without changing the protocol or backend schema. Each Mac resolves its own native binding; the path's native ID is never used to launch another Mac's session. Cross-provider continuations join their source group once the destination records the first prompt and ordinary indexing discovers the new session. Draft desktop composers are not represented as confirmed sessions. Older forks are linked when an import receipt identifies exactly one parent snapshot. Ambiguous or missing legacy lineage remains available as ordinary rows; matching titles alone never create relationships.

Launching uses a separate session-launch lock for duplicate protection. Cached launches work offline and while sync is busy. Adding decision memories to a cross-provider handoff uses a short project lock. When a permission refresh owns that lock, the handoff uses the cached transcript alone. Account, service, resource revision, repository access, and destination prerequisites are revalidated before opening. Missing/corrupt cached history and unavailable local prerequisites remain explicit errors. A prepared copy is preserved if validation or launching fails; uncertain attempts are never automatically resubmitted.

Claude Desktop additionally requires supported CLI flags, a Claude subscription login verified through `claude auth status`, an inactive target copy, and an explicit exact-session confirmation from the CLI. A successful app launch alone is insufficient. Native desktop continuation is disabled for custom native homes that the independently running GUI app cannot be proven to use. CLI discovery handles executable symlinks, PATH, native/Homebrew/npm-user and version-manager locations, and bundled Codex binaries without executing shell startup files.

Terminal runs a private generated command file. Warp uses its supported launch-configuration format; when startup is unconfirmed, Orka offers a manual command without claiming the session opened. iTerm2 opens its documented command-review URL and asks the user to run the command in a tab/window. Launchers preserve literal arguments, the resolved executable, working directory, and PATH. Your own session starts in the folder its CLI resumes from: Codex's latest turn folder, or the folder Claude Code started in or recorded as a relocation. That folder must still belong to the session's repository, as the connected folder, a folder inside it, or a registered Git worktree; otherwise the session starts in its own checkout, then the connected folder. Copies and teammate sessions start in the connected folder. A cross-provider continuation starts in the connected folder, where Orka writes its context file. The launcher exports a native home (`CLAUDE_CONFIG_DIR`, `CODEX_HOME`, `PI_CODING_AGENT_DIR`) only when it is configured or not the tool's default, and otherwise clears it: Claude Code moves its global settings, MCP servers, and sign-in whenever `CLAUDE_CONFIG_DIR` is set, even to `~/.claude`. Consumed startup files remove themselves; failures clean up this attempt's files. An unconsumed iTerm2 review can retain its private launcher. There is no automatic retry or destination switch after a launch request.

Cross-provider launches create a new conversation using an immutable, private context file per source revision. Desktop opens a prefilled composer without sending. CLI starts a fresh interactive process with the continuation instruction as its initial prompt, immediately beginning model work once the destination's own sign-in/trust requirements allow it. Cross-provider commands never receive the source native ID or a resume flag. Existing handoff attribution remains attached to every retained context file.

`session_handoff_prompt` returns a self-contained continuation instruction plus the complete readable conversation and its revision. Copy session prompt works from cached snapshots without an app or repository connection, confirms clipboard success inline, and reports errors inside the menu. It includes inherited Codex history and meaningful repeated turns while omitting injected setup, analysis, and raw tool records. Empty/corrupt history fails visibly; there is no model summary or silent truncation. Async copy/launch responses are discarded when the selection or account/service scope changes.

### Project decisions during pickup

A decision memory records what the project chose and why. Include a failed approach in the rationale when it explains the decision. Use the existing project-memory publication flow to make an accepted decision available on another Mac. A saved candidate stays a private draft until publication.

With Orka's hooks enabled, resuming in Codex or Claude Code can deliver up to two applicable decisions with their rationale. A generic prompt such as “Pick up where I left off” can also retrieve them. Orka uses the current repository and folder, and excludes superseded, withheld, and inaccessible memories. Specific task prompts continue to match memories by relevance.

When opening a session in the other provider, Orka adds applicable decisions from the connected destination folder to the private handoff file and tracks each included source in governed projects. Copy session prompt uses the confirmed folder for your local session when available. In a governed project it supplies memory IDs and revisions so the receiving assistant can fetch the rationale through its own authorized connection.

Download retains the existing ZIP format with original blobs and the full transcript. Native import formats, sync protocols, server packages, and database schemas are unchanged in both hosting modes.

### Launcher verification

Native fixtures verify initial forks, stable reopening, explicit nested forks, and fresh identities for every provider/surface/terminal combination while the sync lock is held, source immutability, cached launches without native bindings, active originals, repository selection, missing CLI support, duplicate launches, account/service/revision changes during preparation, failed launches, and manual fallback. Adapter fixtures verify complete inherited Codex history and Claude message/tool graphs across independent copies. Download checks inspect the real ZIP manifest, original blobs, and complete transcript from cached history with the repository absent. Process checks cover literal shell arguments, large stdout/stderr, failed exit codes, and inherited pipes that must not bypass timeouts. These fixtures never open personal sessions.

Browser checks cover command payloads, source-based defaults, refreshed app availability, local icons and fallback, disabled-menu keyboard navigation, pending-action guards, ZIP saving/cancel/failure, disconnected folders, stale responses, and cleared state across profile/user/service changes. Focus, reduced motion, long titles, and both provider buttons are checked at both window sizes.

An opt-in smoke script uses isolated synthetic resources and fake CLIs, so it cannot submit model work or change personal session history:

```sh
cargo build --manifest-path apps/mac/src-tauri/Cargo.toml
npx tsx scripts/session-launcher-smoke.ts discover
npx tsx scripts/session-launcher-smoke.ts terminal
npx tsx scripts/session-launcher-smoke.ts terminal --handoff
npx tsx scripts/session-launcher-smoke.ts warp
```

The destination commands open the named real terminal. Their JSON reports under ignored `artifacts/` distinguish automatic startup from a verified manual fallback command. For iTerm2, use `iterm2` as the argument and approve its command-review dialog; it must already be installed. The script requires the repository's Node 24+ runtime.

On October 26, 2026, automatic startup in Terminal was verified for both fake CLIs with exact IDs, special-character paths, and native homes. Warp `0.2026.10.14.08.27.01` accepted its launch URI but did not confirm CLI startup; the manual fallback command was verified for both providers. Warp visual inspection was unavailable through the computer-use tool. iTerm2 was absent, so its real command-review flow remains an acceptance check. These checks do not establish signed-installed-app behavior, desktop sidebar registration, other architectures/macOS versions, or physical two-Mac continuation.

Earlier local validation passed 165 standard native tests (seven optional checks excluded from that run), all four selected installed-Codex import integrations, the opt-in AppKit icon check, 15 TypeScript unit tests, and the full browser suite of 251 tests with two workers (25 disabled-ENV cases skipped). This includes all 60 resource-detail checks. Typecheck, lint, formatting, native/frontend builds, strict Clippy, repository boundaries, and the dependency-license inventory also passed. A fresh synthetic smoke run verified automatic Terminal startup and Warp's manual fallback for both providers.

Layout and accessibility were checked at 1160×800 and 900×640, including a long session title. Local Codex, Claude Desktop, Terminal, and Warp icons were confirmed as small PNGs, and previews using those returned icons passed at both window sizes. Run the installed-app icon check with `cargo test --manifest-path apps/mac/src-tauri/Cargo.toml installed_app_icons_are_small_pngs -- --ignored`; it only reads local app icons.

Integration references: [Warp launch configurations](https://docs.warp.dev/terminal/sessions/launch-configurations/), [Warp URI limitations](https://docs.warp.dev/terminal/more-features/uri-scheme), and [iTerm2 command-review URLs](https://iterm2.com/documentation-url-scheme.html).

### Cross-app launcher validation — 1 November 2026

The cross-app launcher passed 173 standard native tests, four installed-Codex import integrations, the read-only installed-app icon check, 15 TypeScript unit tests, and all 258 enabled browser tests (25 disabled-ENV tests skipped). The browser run includes 67 resource-detail checks, with keyboard, accessibility, long-title, clipboard, scope-change, and layout coverage at 1160×800 and 900×640. Typecheck, lint, formatting, repository boundaries, frontend/native builds, and strict Clippy passed.

Real Terminal startup was verified with isolated fake Codex and Claude executables for both exact-session resume and immediate cross-provider initial-prompt delivery. All four checks preserved literal arguments, special-character repository paths, and configured native homes. No model work was submitted or personal session history changed. Warp and iTerm2 were absent on this Mac, so their real-app checks were unavailable; their command construction, review/fallback behavior, and UI wiring remain covered by fixtures. Real Codex/Claude Desktop transfer and real-provider model execution remain release acceptance checks.

### Local fork launch validation — 2 November 2026

The updated launcher passed 175 standard native tests (eight opt-in checks skipped)
and all 68 resource-detail UI checks, including offline launches, duplicate clicks,
stale preparation, keyboard access, reduced motion, and both window sizes. The
installed Codex acceptance check created two independent, readable native forks
from complete cached inherited history while the workspace sync lock was held;
the source files remained byte-for-byte unchanged and no model turn was started.
Real Terminal startup with synthetic Codex/Claude CLIs verified the new fork IDs
and unchanged source bindings, plus both cross-provider initial prompts. Typecheck,
lint, formatting, repository boundaries, strict Clippy, and the bundled debug app
build passed. Desktop GUI transfer and real-provider inference remain separate
acceptance checks.

### Fork list and stable reopening — 2 November 2026

Validation passed 183 standard native tests (eight opt-in checks excluded), 17
TypeScript tests, the full 263-test enabled browser suite (25 disabled-ENV tests
skipped), and all 73 session-detail browser checks after the final menu changes.
The native suite covers reusable fork IDs, explicit nested forks, failed launches,
missing native files, changed native homes, archived Codex paths, source immutability,
legacy receipt recovery, and lineage across Mac-specific import IDs. The isolated
installed-Codex check verified readable, complete inherited history in retained
forks without starting model work.

API/native compatibility passed 11 tests with one disabled-ENV test skipped.
Synthetic real-Terminal launches verified both providers' initial fork IDs and
cross-provider first prompts, then confirmed that reopening keeps the same native
ID and explicit forking adds exactly one child. Clipboard, keyboard, nested focus
restoration, pagination, filtering, accessibility, and reduced-motion layouts were
checked at 1160×800 and 900×640. Typecheck, lint, formatting, strict Clippy,
repository boundaries, and the debug app bundle build passed. The rebuilt native
app was opened against real connected-account data; personal desktop sessions
were not launched as part of verification.

## Validation — 6 October 2026

The app-server transport follows the [official protocol reference](https://learn.chatgpt.com/docs/app-server); compatibility decisions are verified against the receiving executable.

- Reader/index/export fixtures cover Codex `0.155.0-alpha.9.2`, `0.155.0-alpha.16.3`, `0.159.2`, `0.159.3`, and `0.160.0`; Claude `2.1.277`, `2.1.278`, `2.1.283`, `2.1.284`, `2.1.285`, and `2.1.286`. Structural tests also verify that missing or unfamiliar version strings do not reject a recognized layout.
- Real isolated Codex imports on `0.159.2`, `0.159.3`, and `0.160.0` cover legacy, paginated lineage, segmented history, restart, listing, and resume without inference. Original native homes are removed from the fixtures before import.
- An older-server protocol fixture covers missing `codexHome`, unavailable proxy/pagination/project methods, paginated-to-legacy translation, preserved tools/compaction, permission-error propagation, and retry without a duplicate fork.
- An attempted real `0.90.0` test could not start its downloaded executable on this Mac; it stalled before CLI entry. Do not count the older-server fixture as verification of that native release.
- Claude native-copy tests cover mixed producer versions, graph/tool preservation, identity reuse, source immutability, and protection of local edits. They do not claim native Desktop sidebar verification.

Run the standard native suite with `npm run native:test`. To include native integrations with an installed Codex, run:

```sh
cargo test --manifest-path apps/mac/src-tauri/Cargo.toml -- --include-ignored
```

To check another receiving Codex without replacing the installation:

```sh
ORKA_TEST_CODEX_BINARY=/absolute/path/to/codex \
  cargo test --manifest-path apps/mac/src-tauri/Cargo.toml native_import -- --include-ignored
```

For a legacy-only receiver, select `compatibility_native_import_and_read` instead of the pagination-specific tests. Keep compatibility fixtures in `session_compatibility_tests.rs` and decoder cases in `session_translation.rs` whenever adding a new format or native fallback.
