# Onboarding 2.0 testing checklist

What to verify once the new onboarding is built. Each check comes from a decision in `docs/onboarding-2-scope.md`; when a decision is added or changed there, update the matching check here.

- Checks marked **(assumed)** rest on an assumption that is not confirmed yet. Confirm it before treating a failure as a bug.
- Checks marked **(gap)** need something the app does not have today, so they fail until that work lands.
- Run everything at the default window size, 1160×800, unless a check says otherwise.

## The flow

- [x] A new account goes through 11 steps in order: Sign in, Profile, Setup choice, Pick a project, Select what to share, Connect agents, Try a prompt, Invite team, Welcome, Home with the setup checklist, Background sync modal. `tests/ui/onboarding-walk.spec.ts` walks the team, “Just for me” and invited paths from sign-in to the background sync modal, pressing each main button.
- [x] Choosing “Just for me” skips Invite team and nothing else. `tests/ui/onboarding-invite.spec.ts`: it finishes from Try a prompt and never asks who is invited.
- [x] Back returns to the previous step with every earlier choice still in place. `tests/ui/onboarding-walk.spec.ts`, on every step of the team path.
- [x] Quitting mid-flow and reopening resumes at the same step. `tests/ui/onboarding-walk.spec.ts` reopens on every step from Profile to Welcome with the draft as saved. A setup saved by an older build opens on the step that replaced its own (`flow.test.ts`, `tests/ui/onboarding-legacy-drafts.spec.ts`).

- [x] There is no “Set up later” anywhere; the only skips are “Skip” on Connect agents and “Do this later” on Try a prompt. `tests/ui/onboarding-walk.spec.ts` checks every control on all three paths; `tests/ui/onboarding-copy.spec.ts` checks every designed state.
- [x] Onboarding cannot be finished with no project picked or created. `tests/ui/onboarding-walk.spec.ts`. A setup an older build put off reopens while the account has no project (native test).

## Window and layout

- [x] The window opens at 1160×800, split 660 (onboarding) and 500 (visual panel). `tests/ui/onboarding-layout.spec.ts`, on every split screen; `tests/window-size.test.ts` for the window.
- [x] The window cannot be resized to 900×640. `tests/window-size.test.ts`: the Mac, Linux and Windows windows all have a 1160×800 minimum.
- [x] On every stacked screen the content starts 44px below the header, the heading is followed by content at 16px, and blocks are 12px apart. `tests/ui/onboarding-layout.spec.ts`, on 12 screens. Labelled groups follow their frames: 20px on Profile and between per-project groups on Sharing, 12px between the invite groups on Setup, 24px above “Invited”.
- [x] Startup and location screens are full-window with one centred block and no visual panel.
- [ ] No content drifts or overlaps when a state changes; the footer buttons stay in the same place across steps. Not met where the frames draw a change: the sync pill moves content 12px, a chosen Setup card grows 2px, and a toast lifts the footer buttons 1px. `tests/ui/onboarding-layout.spec.ts` checks every other change moves nothing, and that the footer buttons stay put. Copying a prompt on Try a prompt moved the rows below it and re-wrapped the prompt until 2026-12-11; it now moves nothing at either size. Overlap fixed in milestone 9: with three invites, Setup’s last card covered the footer.
- [x] Long lists scroll inside their block and fade at the bottom, never cut off mid-row. `tests/ui/onboarding-layout.spec.ts`: projects, agents and the Invited list, at both sizes. The Invited list at 1160×800 cuts one row’s 1px divider just outside the fade.
- [ ] Every right-panel visual is different from the others and shows none of the person’s real data. Not tested: no check compares the pictures with each other. They are fixed pictures with the sample names the frames draw, and none reads the person’s data.

## Startup and location

- [x] Loading shows the mark and “Opening Thencee”.
- [x] A startup failure shows the reason with no “Error:” prefix, and “Try again” works.
- [x] Running the app from outside Applications shows the location screen. _Checked with the browser fixture; the native location check is unchanged._

## Sign in

- [x] Email sign-in asks for a 6-digit code, for both a new and a returning account. _The app shows one flow for both; which one the account is, the server decides._
- [x] No password field, “Use a password” link or magic-link message appears anywhere. **(gap: app has both today)**
- [x] New and returning people see the same sign-in screen.
- [x] An invalid email shows its error on the field. _Red outline on the field, message in the toast._
- [x] A wrong code and an expired code each show an error, and a new code can be requested. _The server gives one answer for both, so the toast reads “That code is wrong or expired.”_
- [x] “Continue with GitHub” shows the waiting-for-browser state and completes on return. **(assumed: GitHub stays)** _Checked with the browser fixture, not a real GitHub round trip._
- [x] Custom server: an invalid address, an unreachable server and a server with no sign-in methods each show their own state.
- [x] Keychain denied and Keychain locked each show their own state and recover on retry. _Checked with the browser fixture; a real Keychain refusal was not provoked._
- [x] An invite that belongs to another server shows the “Invite on another server” state.
- [x] The headline reads “Knowledge factory for your agents and teams”.

## Profile and setup choice

- [x] Profile cannot continue until the required fields are filled; Company is optional. Required: name, role and at least one agent. On a server that cannot store role and agents, only the name is required.
- [x] Several agents can be selected under “Agents you use”.
- [x] With no pending invite, Setup choice shows only “With my team” and “Just for me”.
- [x] No “Join with an invite” or invite-link button exists anywhere in onboarding.
- [x] With a pending invite for the sign-in email, the screen becomes “Where do you want to start?” and lists every invite first, then “Or start your own”. **(gap: no lookup by email today)** Checked in the app against a fixture and on the server by `invite-lookup.integration.ts` (orka-api #166). Not checked against a deployed server, which does not have #166 yet.
- [x] With several invites, each can be selected, and the main button names the one chosen (“Join acme-web”).
- [x] Joining from an invite skips project and sharing setup and lands on Connect agents. **(assumed: landing page)** “Back” is off there, because the invite is already accepted.
- [x] An `orka://join` link still opens the join dialog outside onboarding. Unchanged, and checked by the existing join specs. During onboarding the link opens the dialog over the step instead (milestone 8, below).

## Projects

- [x] “Find projects” lists projects from Claude Code and Codex history. Checked with a fixture for the list; the reading of history itself is the existing native scan and its tests.
- [x] While finding, the list block shows “Finding your projects” with a rotating loader and no progress bar or modal.
- [x] The list shows a count (“2 of 7 selected”) that updates on every tick.
- [x] There is no search and no select-all. **(gap: app has both today)**
- [x] There is no “Connect a GitHub repository” action on this step.
- [x] The main button is disabled with nothing selected.
- [x] A row that needs access shows “Needs access” and “Give access”, and cannot be ticked until access is given. **(assumed)**
- [x] “Give access” opens the folder picker at that project’s path, and the row becomes selectable afterwards. Checked with a fixture; not checked against a real macOS privacy refusal.
- [x] With no history found, the “Nothing found” state appears with a way to add a folder.
- [x] Unreadable history shows “Can’t read history”.

- [x] With nothing found, “Create a project” opens the macOS folder sheet; “Add a folder” still opens the folder picker. **(gap: no folder creation today)** It opens the Thencee dialog that replaced the sheet (decided 2026-12-09); its “Where” field opens the folder picker.
- [x] Creating makes a real folder at the chosen place and a project with the same name, and the list shows it selected with “1 of 1 selected”. The folder is made by the native `create-folder` action (native test); the list is checked with a fixture. The project itself is made when sharing starts, as for any other folder.
- [x] Cancelling the sheet returns to “No projects found” with nothing created.
- [ ] A folder name that already exists, or a place that can’t be written to, shows the system’s own error and creates nothing. Nothing is created (native test). The message is Thencee’s own, in the footer toast, because the dialog replaced the macOS sheet.
- [x] A created project can be carried through sharing, agents and a first prompt like any other. Not yet checked: those steps arrive in milestones 4 to 6. `tests/ui/onboarding-walk.spec.ts`: the “Just for me” walk creates its project and finishes with `onboarding_finished:solo:created:c`.

## Sharing

- [x] Three types are listed: Sessions, Skills, Memories. Plans does not appear.
- [x] Each type has an on/off toggle and a choice of “Private cloud” or “Team shared”.
- [x] “Just for me” accounts see the solo version of this step.
- [x] Turning every type off shows the “Sharing is off” callout above the list, and “Connect agents” stays enabled.
- [x] Continuing with nothing shared adds “Turn on sharing” as the first Home checklist step, making seven. **(gap)** With one step already done the count reads “1 of 7”, and “Turn on” opens the project’s sharing settings.
- [x] “Set per project” shows one row per project. **(gap: no per-project setting today)** One group of three rows per project, as drawn.
- [x] Returning account on a new Mac: a folder that matches an existing project shows “Goes to” and a pill with that project’s name, with no prompt to choose. Checked with a fixture that answers as the server does for a matched folder; not checked against a real second Mac.
- [x] A folder with no match shows “Goes to New project”.
- [x] The pill opens a menu of projects plus “Create a separate project”, and the choice shows on the pill.
- [x] The main button is never blocked by project matching. **(gap: `needsChoice` blocks today)**
- [x] A brand-new account never sees the “Goes to” line.

## Sync

- [x] Sync starts as soon as sharing is set; there is no sync step or sync screen.
- [x] The header pill shows “Syncing” with shimmering text and a rotating loader.
- [x] When sync finishes, the pill turns green “Synced” briefly, then hides.
- [x] Going offline turns the pill to “Offline”; coming back returns it to “Syncing”.
- [x] A project that needs access, a resource kept local and a changed folder connection each turn the pill to “Needs attention”. **(assumed: one pill for all three)**
- [x] Clicking the pill during onboarding does nothing.
- [x] No sync problem disables a main button on any step.
- [x] The same pill, in the same state, is in the Home header after onboarding. It shows while the first sync runs or needs attention, and the header goes back to its usual status once that sync is done.
- [ ] Every sync problem can be seen in detail and fixed from Home. **(gap: Home sync panel not designed)** Not designed. The Home pill opens the existing sync panel, which lists each problem with its own action. Since milestone 9 the “Resume” rows are gone; a changed folder connection and what was kept on this Mac have no detail or fix there.

## Connect agents

- [x] With nothing connected, “Try a prompt” is disabled and “Skip” works. **(assumed)**
- [x] “Connect” on a local row goes straight to a green “Connected” in one click: no browser opens and no waiting state shows. Checked with a fixture; a real install from a release build was not run on this machine.
- [x] “Connect” on a hosted row opens the browser and shows “Waiting for browser”, then a green “Connected”. **(assumed)** The app copies the server address and opens the agent’s own connector page; the row turns green when the server lists the new connection. Checked with a fixture, not against claude.ai or ChatGPT.
- [x] A failed connection shows a toast naming the agent, and that row’s button becomes “Retry”, and Retry works.
- [x] Connecting one agent enables “Try a prompt”.
- [x] All four built-in rows can be connected at once.
- [x] “Set up” on another agent copies a setup prompt and shows “Prompt copied”. **(assumed; gap: no destination today)** The prompt asks the agent to add the server’s hosted address; on a server with no hosted address these rows read “Not on this server”.
- [x] On a server with no hosted connection, hosted rows are dimmed and read “Not on this server”. **(assumed)**
- [x] Closing the browser without approving returns a hosted row to “Connect”. The app cannot see the browser tab, so the row returns to “Connect” eight seconds after the app is in front again with no new connection, or after ten minutes.

## Try a prompt

- [x] Three prompts are listed, and “Copy” puts the exact text on the clipboard and shows “Copied” on that row only. Nothing moves and no prompt re-wraps when it is copied (`tests/ui/onboarding-layout.spec.ts`, at 1160×800 and 1440×900).
- [x] The pill reads “Waiting for your agent” until an agent makes a call, then “Agent connected”. **(gap: no first-call signal today)** A local agent’s calls are seen on the Mac; a hosted agent’s need orka-api with the agent activity endpoint.
- [x] After a wait with no call, the pill reads “No call yet” and “Do this later” appears. **(assumed: wait length not chosen)** The wait is one minute.
- [x] An expired agent sign-in shows “Agent sign-in expired”. Shown when the only agent is a hosted one whose connection has expired.
- [x] “Invite team” is enabled in every state.
- [x] Skipping this step leaves “Run your first prompt” unticked on the Home checklist. The step is ticked only by an agent call that counts as “it worked” for the prompt set, so skipping leaves it open.

## Invite team

Tests are in `tests/ui/onboarding-invite.spec.ts` unless a line names another.

- [x] The step is one block: an email area on top, and a bar with the project selector, “Copy link” and “Send invite”. No dialog opens and no link field shows.
- [x] The email area has the keyboard focus as soon as the screen opens; typing works without a click.
- [x] Typing a comma after an email turns it into a pill with a cross; spaces around the comma don’t matter. A semicolon, a space or Enter does the same.
- [x] The cross removes that pill only, and Backspace in an empty line removes the last pill.
- [x] Pasting a comma-separated list makes one pill per email.
- [x] “Send invite” is dimmed and disabled with no email; with one complete email it becomes active in the light primary style, and goes back to dimmed if the last pill is removed.
- [x] With several emails the button counts them (“Send 3 invites”). It counts the emails that can be sent, so a red pill is left out of the number, as frames 05 and 06 draw it.
- [x] An incomplete email shows as a red pill with a toast, “… isn’t a full email address.”, and nothing is sent. The toast stays until the pill is removed.
- [x] An already-invited email shows as a red pill with a toast, “… is already invited.”, and nothing is sent. “Already invited” is judged against the chosen projects: an email invited to another project is fine once that one project is not the choice. The server makes the same check and its refusal is shown the same way.
- [x] The same email typed twice is invited once.
- [x] While sending, the button reads “Sending” and cannot be pressed twice. The pills, the field and the project selector are locked too.
- [x] Sent emails leave the field and appear at the top of “Invited”.
- [x] A failed send keeps the pills and shows “Couldn’t send the invites.” with “Try again”. When only some deliveries fail, those pills stay and the rest move to “Invited”.
- [x] The project selector menu lists “All projects” and each project, with a check on the current choice; the invite covers only what is selected. Needs orka-api with batch invites (orka-api#178). On a server without it the menu lists the projects only and one is always chosen.
- [x] “Copy link” puts a link for the current project choice on the clipboard and shows “Link copied” for two seconds. Not verified against a real server: that the copied link opens and joins.
- [x] If copying fails, the toast shows the link so it can be selected by hand. A real link is longer than the toast, so it is cut short there; see the gap ledger.
- [x] On a server that cannot send email, the block shows the link with “One use · Expires in 24 hours” and has no “Send invite”.
- [x] A copied link works once and stops working after 24 hours. Proved on the server, not in the app: `tests/invite-batch.integration.ts` in orka-api#178.
- [x] “Finish setup” is enabled with nobody invited.
- [x] “Invite a teammate” then stays open on the Home checklist. `tests/ui/onboarding-home.spec.ts`.
- [x] Inviting someone here ticks “Invite a teammate” on the Home checklist. Home asks the same invite list the step shows (`tests/ui/onboarding-home.spec.ts`); on a server without batch invites that list is empty, and the step is ticked once the teammate joins.
- [x] With more invited than fit (four rows at 1160×800), the list scrolls inside its block and the footer stays put.
- [x] More pills than fit on one line wrap to the next, and the area scrolls before it pushes the bar down.
- [x] A “Just for me” account never sees this step.

## Full screen

- [x] Going full screen (1440×900 and above) on any step matches the 1440×900 design for that state: nothing stretches, overlaps or leaves the visual panel cut off. `tests/ui/onboarding-layout.spec.ts`, on 14 screens and Welcome, at 1440×900 and 1728×1117.
- [x] Leaving full screen returns to the 1160×800 layout with no state lost. `tests/ui/onboarding-layout.spec.ts`: Profile, project ticks, sharing choices, invite pills with a toast, and a connected agent.

## Errors

- [x] Every error shows as a toast at the bottom left of the onboarding side, with a warning icon; no red text appears under a field or beside a button. `tests/ui/onboarding-errors.spec.ts`, for all 22 errors.
- [x] A retryable failure (couldn’t save, couldn’t send, couldn’t save connection) has “Try again” in the toast, and pressing it retries. `tests/ui/onboarding-errors.spec.ts`: Try again by Tab and Enter, and by Space, makes the call again. A failed agent connection keeps Retry on its row instead.
- [x] A toast for a failed action that holds up the step stays until Try again works or something on the step changes: profile not saved, setup choice not saved, invite not joined, projects not checked, folder not made (decided 2026-12-11). Any other failed-action toast leaves after a few seconds; a toast for bad input stays until the input is fixed. `tests/ui/onboarding-errors.spec.ts`: each of the five stays past 30 seconds and a failed Try again, then leaves when Try again works and, separately, when something on the step changes. The other failed-action toasts leave after five seconds, and every bad-input toast stays until fixed (“Enter your name.” left on its own before milestone 9).
- [x] A second error replaces the first toast; they never stack. **(assumed)** `tests/ui/onboarding-errors.spec.ts`, on Invite, Pick a project and Sign in.
- [x] The toast is announced by VoiceOver and its action can be reached with the keyboard. `tests/ui/onboarding-errors.spec.ts`: an assertive live region that is in place before the error, and Try again by keyboard. Not heard with VoiceOver on this machine.
- [x] The toast never covers the main button or the back button, at 1160×800 or full screen. `tests/ui/onboarding-errors.spec.ts`, all 22 errors at 1160×800 and 1440×900.
- [x] The bad field or pill keeps its red outline while the toast shows. `tests/ui/onboarding-errors.spec.ts`, at both sizes: the sign-in email, the server address, Profile’s Name and the invite pills. The outline goes when the field is edited; the Name outline also goes when another choice clears its toast, and the server address outline when leaving the screen does. The server address and Name were given the outline on 2026-12-11; their frames draw none (see the gap ledger).

## Toast position

- [ ] On steps with a back button, the toast sits in the footer row between the back button and the main button, and nothing moves when it appears. It sits between them on all 13 such errors (`tests/ui/onboarding-errors.spec.ts`), and content does not move, but the footer buttons move up 1px, as the Profile frames draw.
- [x] On Profile it sits at the left of the footer row; on Sign in and Location it sits at the bottom left, above the terms line.
- [x] A long message is shortened to fit the row; the toast is never taller than one line and never covers a list, a field or a button. `tests/ui/onboarding-errors.spec.ts`, at both sizes.

## Try a prompt · by scenario

The scenario table and the four prompt sets are in `onboarding-2-scope.md`, under Connect agents and try a prompt.

- [x] Team account with existing projects: the three read prompts mention teammates.
- [x] Joined from an invite: the same team read prompts.
- [x] “Just for me”: the prompts say “I” and “my”, never “teammates”, and the main button is “Finish setup”.
- [x] New project created in onboarding: the three prompts ask the agent to save something, and none asks it to find anything.
- [x] After the agent saves a memory, session or skill to the new project, the pill reads “Saved to your library” and the item is in the project. **(gap: no write signal today)** Checked with a fixture for the pill and a native test for the signal; not run with a real agent.
- [x] Sharing off for every type: two connection prompts show, and neither needs library content to succeed.
- [x] Skipping Connect agents skips this step, and “Run your first prompt” stays open on the Home checklist. Both checked; the checklist step stays open until an agent call counts as “it worked”.
- [x] When two scenarios apply (for example “Just for me” with sharing off), the set follows the tie-break order in the scope file.
- [ ] A read prompt never names a topic that is not in the person’s library. **(assumed)** Not done: the prompts are the fixed lines in the scope table, which name “auth” and “checkout”. Sync has only just started on this step, so the library cannot be searched for a topic yet.
- [ ] Every prompt on every path can be completed by Claude Code and by Codex with the tools Thencee gives them. Not verified: no real agent was run against these prompts on this machine.

## Background sync modal

- [x] The modal’s heading reads “Always have the latest from your team?”.
- [x] For a “Just for me” account the heading reads “Always have the latest in every agent?”, and no line mentions a team or shared updates. The second line reads “Every agent gets your latest work”.
- [x] “Turn on” shows “Turning on…” with both buttons disabled until macOS answers.
- [x] With Thencee’s login item switched off in macOS, the modal changes to “Allow Thencee in System Settings”, and “Open System Settings” opens Login Items & Extensions. **(assumed; gap: full page today)** Checked with the browser fixture; a real Login Items refusal was not provoked.
- [x] Coming back after allowing it turns sync on without another press.
- [x] Any other failure shows a toast with “Try again”, and the modal stays open.
- [x] On success the modal closes, a toast says “Background sync is on.”, and “Turn on background sync” is ticked on the checklist. The frame “05 Turned on” still draws the step open; the app follows the scope.
- [x] “Not now” closes the modal, and the checklist step stays open; the modal does not come back by itself. Escape does the same, except while “Turning on…”.

## Join link during onboarding

- [x] Opening an invite link on any onboarding step shows a “Join …?” dialog over that step. **(assumed; gap: app shell today)** Checked on Profile, Pick a project and Select what to share.
- [x] “Join” lands on Connect agents; “Cancel” returns to the same step with every earlier choice kept. A typed name and the chosen projects are kept, and focus returns to where it was.
- [x] An expired link shows “This invite has expired” and returns to setup. A link that is not a valid invite shows the same dialog, and so does a join that fails because the invite ran out meanwhile.
- [x] Opening a link before sign-in does not lose the invite: it is offered after sign-in. Checked with the browser fixture.

## Telemetry

- [x] Every onboarding step sends “shown”, then “completed” or “skipped”, once each, in order, with time on step. `tests/ui/onboarding-telemetry.spec.ts`, on all three paths. Fixed in milestone 9: most steps never sent “completed” or “skipped”, and Pick a project sent nothing.
- [x] Every button, menu choice, toggle and selector on every onboarding screen and modal sends an event when used. Walk each screen and tick each control off against the event list. `tests/ui/onboarding-controls.spec.ts` presses every control on every screen and modal and checks each event against the catalogue. Four sent nothing before milestone 9. The “Goes to” pill and the invite project selector send on a choice, not on opening.
- [x] Every toast sends an event with its error kind. `tests/ui/onboarding-controls.spec.ts`, every kind in the catalogue. A Terms or Privacy Policy link that would not open sent nothing before milestone 9.
- [x] Finishing onboarding sends one “completed” event with the path taken (team, solo, invited; created or scanned project; prompt set). `tests/ui/onboarding-telemetry.spec.ts`: one `onboarding_finished` per path (team, solo, invited).
- [x] No event carries an email, name, company, folder path, project name, prompt text, invite link, token or server address. Inspect the payloads, not the code. `tests/ui/onboarding-telemetry.spec.ts` reads every payload on all three paths.
- [x] Counts are sent as buckets (zero, one, several), never exact numbers. `tests/ui/onboarding-telemetry.spec.ts`.
- [x] Every event name the renderer sends is in `product-events.txt`; an unlisted name is rejected. `tests/ui/onboarding-telemetry.spec.ts` checks every event against the catalogue; the native tests reject unlisted names and private values.
- [x] On a self-hosted server nothing is sent. `tests/ui/onboarding-telemetry.spec.ts` walks a self-hosted server and records no usage call; natively a self-hosted server turns usage off.
- [x] The old onboarding event names are gone from the catalogue and the code. `tests/product-event-catalogue.test.ts` lists only the seven new onboarding events; a search of the code finds none of the old names.

## Removed with the old onboarding

- [x] No password field, “Use a password” link or magic-link waiting screen exists anywhere.
- [x] A server offering only passwords shows “No sign-in methods”, with the line about asking the admin for email code sign-in. _The line follows the frame: “This server has no sign-in methods turned on. Ask its admin, or change server.” It does not name email code sign-in._
- [x] There is no sync step, no “Start syncing” button, no “Set up later”, no “Resume setup” row in the sync panel, and no full-page “Background sync is off”. Removed in milestone 9. `tests/ui/onboarding-copy.spec.ts` checks every designed state for them, `sync-panel-model.test.ts` that a paused setup has no row, and a native test that the old setup actions are refused.
- [x] The window cannot be made smaller than 1160×800, in onboarding or after. Check the rest of the app still lays out at that minimum. `tests/window-size.test.ts` for every platform. The rest of the app is checked at that size by the state gate, the rendered audit and the UI suite, which all run at 1160×800.
- [x] An emailed invite opened by a different signed-in email joins the project; it is not refused. Proved on the server (orka-api#178: `TestDashboardJoinsThroughTheBridge`, `tests/project-invite.integration.ts`). Not run from the app against a real server.

## Pixel check

- [x] Every frame listed in `onboarding-2-frames.md` has a capture of the running app in that state, at 1160×800 and at 1440×900, compared with the Figma frame. `tests/pixel/onboarding-2.spec.ts` captures and compares all 95 frames at both sizes.
- [ ] Differences in position, size, spacing, colour, radius, type size and weight, and copy are fixed. Font smoothing differences are the only ones allowed. Not all: 83 of 95 frames match at 1160×800 and 85 at 1440×900. The rest differ where the frames are out of date or disagree with the app, each recorded in the gap ledger: the four Home frames (app shell and layout) and the six background sync frames (a third Home drawn under the modal), both out of date as decided on 2026-12-11; Welcome at 1160×800 (outlined “Welcome to”); and “01 Sign in · 09 Server · Invalid address” at 1160×800, whose frame does not draw the red outline decided on 2026-12-11. “02 Profile · 04 Name missing” matches at both sizes since its frame was redrawn on 2026-12-11.

## Home checklist and background sync

- [x] The checklist has six steps: Run your first prompt, Turn on background sync, Invite a teammate, Connect a GitHub repo, Try a teammate’s skill, Connect a second agent. “Connect a GitHub repo” is left out on a server that cannot link repositories.
- [x] Steps already done in onboarding arrive ticked. Each is read from real state: an agent call, background sync on, an invite or a second member, a linked repository, two connected agents.
- [x] To-do steps come first and finished steps sink to the bottom.
- [x] “Try a teammate’s skill” is locked until a teammate shares one.
- [x] The progress ring and count match the ticked steps.
- [x] The background sync modal appears on Home after onboarding ends, once.
- [ ] “Turn on” also turns on open at login and the menu bar item, and all three can be changed in Settings. **(assumed)** Not done: “Turn on” changes background sync only. Follow-up.

## Plans

- [x] No onboarding screen or copy mentions plans. `tests/ui/onboarding-copy.spec.ts`. Home’s app shell shows Plans, as the Home frames draw it.
- [ ] The onboarding PR works whether or not the Plans cleanup PR has landed. Not checked: that PR is not in this stack. Onboarding names no plans, but Home’s “Turn on sharing” still reads a project’s plan setting.

## Copy

- [ ] The product is called Thencee everywhere; “Orka” appears nowhere in onboarding. `tests/ui/onboarding-copy.spec.ts` passes, apart from what the frames draw: the background sync modal’s picture shows a project called “Orka Public” to everyone. Left as drawn, with a question for design in the gap ledger.
- [x] Step headings are questions; the sign-in headline is a statement. `tests/ui/onboarding-copy.spec.ts`. Welcome’s heading, “Welcome to Thencee”, is a statement, as drawn.
- [x] Main buttons name the next step. `tests/ui/onboarding-walk.spec.ts` presses them by name: “Choose setup”, “Choose projects”, “Choose what to share”, “Connect agents”, “Try a prompt”, “Invite team”, “Finish setup”, “Open Thencee”.
- [x] No “we” or “us”; “agent”, not “AI tool”; “teammate”, not “member”. `tests/ui/onboarding-copy.spec.ts`. Two prompts on Try a prompt are in the person’s own words (“our team’s review skill”, “what we just did”), as the scope’s prompt table has them.
- [x] The destinations read “Private cloud” and “Team shared”. `tests/ui/onboarding-copy.spec.ts` and `tests/ui/onboarding-sharing.spec.ts`.
- [x] All labels are sentence case. `tests/ui/onboarding-copy.spec.ts` checks every heading and button. “Privacy Policy” on sign-in is drawn that way.

## Not designed yet

These have no approved frames, so they are not built and have no checks: the Home sync panel’s detail for “Needs attention”, the Home checklist beyond its first-run and sharing-off states, the Welcome screen’s states, and the invited person’s Home. The app keeps what it has today for each.
