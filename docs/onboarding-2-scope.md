# Onboarding 2.0 scope

A running log of what was decided while designing the new onboarding, kept as a reminder for whoever builds it. Add to it as each design section is approved.

- **Design file:** Figma “Orka-Product”, page “Onboarding 2.O”.
- **Happy flow:** section “Onboarding 2.0 · 1160×800” (11 steps).
- **States:** sections “Onboarding 2.0 · States · NN …”, one per step group.
- **Full screen:** each approved states section has a 1440×900 version beside it, named the same plus “· 1440×900”, for when the window is full screen during onboarding.
- **Flow map:** FigJam “Orka Onboarding 2 · User flow”, the two Mac sections.
- **Copy rules:** the `thencee-ux-copy` skill.
- **Testing checklist:** `docs/onboarding-2-testing.md`, what to verify once this is built. Update it with every decision logged here.

Each line below is marked **Decided** (Pratham chose it), **Assumed** (the designs assume it; confirm before building) or **Gap** (the designs need something the code does not have today).

## Section status

| #   | Section                         | Design              | Notes                                                                                                                                          |
| --- | ------------------------------- | ------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------- |
| 00  | Startup and location            | Approved 2026-12-09 | 4 states                                                                                                                                       |
| 01  | Sign in                         | Approved 2026-12-09 | 15 states                                                                                                                                      |
| 02  | Profile and setup choice        | Approved 2026-12-09 | 10 states, including “Invites found”                                                                                                           |
| 03  | Projects                        | Approved 2026-12-09 | 11 states, including “Create a project” and “Project created”; today’s “Add project” and “Select projects”                                     |
| 04  | Sharing                         | Approved 2026-12-09 | 10 states plus “Home · Sharing off”; today’s “Review”                                                                                          |
| 05  | Sync                            | Approved 2026-12-09 | 6 frames: the header pill in 4 states, and on Home in 2                                                                                        |
| 06  | Connect agents and try a prompt | Approved 2026-12-09 | 12 states: 7 for Connect agents, 5 for Try a prompt. Prompt sets by scenario are a table in this file, not frames. New steps, no screens today |
| 07  | Invite                          | Approved 2026-12-09 | 15 states, at both sizes                                                                                                                       |
| 08  | Background sync and join link   | Approved 2026-12-09 | 9 states: 6 background sync, 3 join link. “Set up later” is removed, so it has no states                                                       |

## The flow

- **Decided:** 11 steps: Sign in → Profile → Setup choice → Pick a project → Select what to share → Connect agents → Try a prompt → Invite team → Welcome → Home with setup checklist → Background sync modal.
- **Decided:** “Just for me” on Setup choice skips Invite team only.
- **Decided (2026-12-09):** Pending invites are found automatically from the email the person signed in with. They no longer need to paste an invite link to join. **Gap:** today joining needs the link (`orka://join`); there is no lookup of pending invites by email.
- **Decided (2026-12-09):** When invites are found, Setup choice becomes “Where do you want to start?”. It lists every invite first (there can be several, each selectable), then “Or start your own” with “With my team” and “Just for me”. The start-your-own options show no benefits list here, because someone on the team already uses Thencee.
- **Decided (2026-12-09):** Choosing an invite and continuing takes the person straight to the page that matters, skipping project and sharing setup. **Assumed:** that page is Connect agents, as in the earlier decision for joining by link; confirm.
- **Decided (2026-12-09):** There is no invite-link button in onboarding any more. “Join with an invite” is removed from every Setup choice state, since detection replaces it. Someone with no detected invite sees only “With my team” and “Just for me”.
- **Assumed:** Invites are listed as projects (“acme-web · Invited by Maya · 4 teammates”). Pratham also called them workspaces and teams; the unit name is not settled.
- **Gap:** an invite sent to a different email than the one used to sign in has no path inside onboarding now. The `orka://join` link still opens the app’s join dialog outside onboarding.
- **Decided (2026-12-09):** There is no “Set up later” exit from onboarding. Nobody leaves before picking or creating a project, so today’s empty “Start with a project” page and the “Resume setup” entry in the Sync panel are not carried over. The only skips are “Skip” on Connect agents and “Do this later” on Try a prompt.
- **Decided:** Background sync is asked in a modal on Home after onboarding ends, not as a step inside it.

## Window and layout

- **Decided:** Design size is 1160×800, the window’s default size (`apps/mac/src-tauri/tauri.conf.json`).
- **Decided:** Split screens are 660 for onboarding (580 of content) and 500 for the visual panel, a 57/43 split.
- **Decided (2026-12-09):** The minimum window size is 1160×800, during onboarding and after. There are no designs below it. **Gap:** `minWidth` and `minHeight` are 900×640 in `tauri.conf.json`; the rest of the app has not been checked at a 1160 minimum.
- **Decided (2026-12-09):** On every stacked screen the content starts 44px below the header. The heading is followed by the content at 16px. Blocks under the heading sit in one container with a 12px gap (20px between labelled groups). List items sit in a list container with a 12px gap; a labelled group is the label plus its list.
- **Decided (2026-12-09):** Any block made of an icon, text and buttons uses one spacing: icon to text 12, title to line 10, text to buttons 20, button to button 12. The benchmark is “04 Pick a project · 01 Detect”. A secondary button is the same size as the primary, in a dark style.
- **Decided:** Startup and location states are full-window with one centred block and no visual panel.
- **Decided:** Sign-in problem states (server, Keychain, no methods) stay in the split layout.

## Sign in

- **Decided (2026-12-09):** Email sign-in is by 6-digit code only, for both sign-up and log-in.
- **Decided:** No password sign-in anywhere. The “Use a password” link, the password form and the password-only server state are removed from the designs. **Gap:** the app has password sign-in today, and some self-hosted servers offer password only. What those servers show is undecided; see Open questions.
- **Decided (2026-12-09):** A self-hosted server that offers only password sign-in shows the “No sign-in methods” state, with a line telling the person to ask their admin to turn on email code sign-in.
- **Decided:** No magic link. “Magic link sent” and “magic link expired” have no new screen. **Gap:** the app sends a link and a code today.
- **Decided:** One sign-in screen for new and returning people. There is no separate “Welcome back”.
- **Decided (2026-12-09):** “Continue with GitHub” stays next to the email code.
- States designed: default, email entered, GitHub waiting for browser, enter code, invalid email, code incorrect or expired, loading sign-in options, server address, invalid server address, can’t reach server, couldn’t save connection, no sign-in methods, Keychain denied, Keychain locked, invite on another server.

## Startup and location

- **Decided:** Loading shows the mark and “Opening Thencee”, not bare “Loading…”.
- **Decided:** A startup failure shows the reason without the raw “Error:” prefix, with “Try again”.
- **Assumed:** No “Open Applications folder” button on the location screen; the app has no such action today.

## Projects

- **Decided (2026-12-09):** The project list shows a count beside its title (“2 of 7 selected”). No search and no select-all. **Gap:** the app has both today.
- **Decided (2026-12-09):** No “Connect a GitHub repository” in the onboarding projects step. It lives on the Home checklist only. **Gap:** today it is a secondary action on Add project, with its own setup form.
- **Decided (2026-12-09):** Finding projects is shown inside the list block (“Finding your projects”), not in a modal over a blurred page. There is no progress bar; the loader icon rotates. The design frame is static, so the rotation is a build note.
- **Decided (2026-12-09):** When the scan finds nothing, the person can create a project from onboarding. “Create a project” opens the native macOS folder sheet; they name the folder and choose where it goes. Thencee creates that folder on the Mac and a project with the same name, and the list then shows it, already selected. “Add a folder” stays as the second option for a folder they already have. **Gap:** the app can pick an existing folder today, not create one.
- **Decided (2026-12-09):** “Create a project” is a Thencee modal (name and location fields, “Create”, “Cancel”), approved as drawn. The location field opens the system folder picker. **Assumed:** the default location is `~/Developer` when it exists, otherwise the home folder.
- **Assumed:** a created project has no history, so its row reads “New folder” and shows no agent logos.
- States designed: create a project (folder sheet), project created, detect, finding projects, none selected, some selected, all selected, some need access, nothing found, can’t read history, folder needs access.
- **Assumed:** A row that needs access shows “Needs access” and a “Give access” button, and cannot be ticked until access is given.
- **Assumed:** “Find projects” reads Claude Code and Codex history, not folders. The copy says so: “Thencee looks for projects you’ve used with Claude Code and Codex.” Checked in `apps/mac/src-tauri/src/onboarding/discovery.rs`.

## Plans

- **Decided (2026-12-09):** Plans are being removed from the product. Onboarding is designed as if they are already gone: the sharing step has three types (Sessions, Skills, Memories), and no onboarding copy mentions plans.
- **Decided (2026-12-09):** Removing Plans from the app is a separate cleanup PR, not part of the onboarding PR. The onboarding PR must not depend on Plans, and must not do the cleanup either.
- The Home design frames (steps 10 and 11) still show Plans in the sidebar and in the summary cards, because that is the app shell as it is today. The cleanup PR owns that change; the Home frames should be updated when it lands.

## Sharing

- **Gap:** today’s Review step has four types, including Plans, and its modes are “Share automatically” and “Only when asked”. The new step has three types and the modes below.
- **Gap:** “Set per project” assumes a per-project sharing setting, which does not exist today.
- **Decided (2026-12-09):** A folder that may belong to an existing project is matched automatically; onboarding never stops to ask. If the server suggests a match, the folder goes to that project. If it does not, the folder becomes a new project. The folder card shows the label “Goes to” and a dropdown pill with the project name (“acme-web”, or “New project”); the pill opens the menu of projects plus “Create a separate project”. These states stay in onboarding for a returning account on a new Mac or a reinstall, the only case that reaches them. The main button is never blocked by this.
- **Gap:** today the review step blocks “Start syncing” until a project is chosen whenever the account can see any project (`needsChoice` in `apps/mac/src/components/onboarding/onboarding.tsx`), and with no server match it offers the whole catalog. Both behaviours change: no block, and no match means a new project.
- **Assumed:** a wrong automatic match is corrected with “Change” here or later in project settings. Nothing warns the person that a match was made beyond the line on the card.
- **Decided (2026-12-09):** Someone can turn every type off and still continue; “Connect agents” stays enabled. The screen then shows a warning callout above the list, not a grey note under it: “Sharing is off. Agents you connect will have no library to use. Turn on at least one.”
- **Decided (2026-12-09):** If they continue with nothing shared, the Home setup checklist gains a first step, “Turn on sharing”, ahead of “Run your first prompt”. The checklist then has seven steps. **Gap:** the checklist needs to know that sharing is off for every type.
- **Assumed:** The callout is neutral grey with a warning icon. The Figma library has no amber colour; the code has `--amber-text` and `--amber-surface`, but the callout follows the frame and stays grey.
- **Decided:** The two destinations are named “Private cloud” and “Team shared”, chosen per resource type (Sessions, Skills, Memories), each with an on/off toggle.
- **Gap:** the app’s strings today are “On this Mac” and “Shared with team”.

## Sync

- **Decided (2026-12-09):** Sync is not a step. It runs in the background from the moment sharing is set, and onboarding only shows its status in a pill in the header. Nothing opens from the pill during onboarding. The same pill carries on in the Home header.
- **Decided (2026-12-09):** Pill states: “Syncing” (text shimmers, loader rotates), “Synced” (green, shown briefly, then the pill hides), “Offline”, “Needs attention”. The shimmer and rotation are build notes; the frames are static.
- **Decided (2026-12-09):** A sync problem never blocks a step. Every main button stays enabled, and anything unresolved carries over to Home.
- **Gap:** today sync is a full onboarding step with a per-project list, an offline screen, “One project needs access” (Give access, Retry this project), “Some resources were kept local” (Scan again) and “Folder connection changed” (Review destinations). None of those have an onboarding screen now. Their detail and actions must live in the Home sync panel, which this onboarding design does not cover.
- **Assumed:** “Needs attention” covers all three problem kinds: needs access, kept local and connection changed.

## Connect agents and try a prompt

- States designed for Connect agents: none connected, waiting for browser, connected, couldn’t connect, all connected, setup prompt copied, hosted not available.
- States designed for Try a prompt: waiting, prompt copied, agent connected, no call yet, agent sign-in expired.
- **Decided (2026-12-09):** Local agents connect in one click. “Connect” goes straight to a green “Connected”, with no browser step and no waiting state.
- **Assumed:** only hosted agents open the browser. Their “Connect” becomes “Waiting for browser” while the approval is open, then a green “Connected”.
- **Assumed:** each agent row carries its own state. A failure shows a toast, “Couldn’t connect Codex.”, and that row’s button becomes “Retry”; other rows are unaffected.
- **Assumed:** “Try a prompt” is disabled until at least one agent is connected. “Skip” is always available.
- **Decided (2026-12-09):** For agents without a built-in connection (Cursor, GitHub Copilot, Gemini CLI, Windsurf, Cline, OpenCode, Zed), “Set up” copies a setup prompt and the row shows “Prompt copied”. **Gap:** the setup prompt for each agent has to be written.
- **Assumed:** on a server with no hosted connection, the hosted rows stay in the list, dimmed, with “Not on this server” in place of the button.
- **Assumed:** “Copy” on a prompt turns into a green “Copied” for a moment, on that row only. **Decided (2026-12-11):** the button keeps a fixed place in the row, so a long prompt never re-wraps and nothing moves when it is copied.
- **Assumed:** the status pill on Try a prompt has four states: “Waiting for your agent”, “Agent connected”, “No call yet” (after a wait with no call; a “Do this later” link appears beside the main button), and “Agent sign-in expired”. The main button, “Invite team”, is enabled in all of them; this step never blocks.
- **Assumed:** how long “Waiting for your agent” lasts before it becomes “No call yet” is not chosen.
- **Decided (2026-12-09):** The prompts on Try a prompt depend on the path the person took, so every path has a prompt that can succeed and that Thencee can detect. There is one Try a prompt design; only the three prompt lines and the success signal change. This table is the source for which set to show; there are no separate frames per path.

  | #   | Scenario                          | How to tell                                             | What the library holds              | Prompt set                | What counts as “it worked”                                           |
  | --- | --------------------------------- | ------------------------------------------------------- | ----------------------------------- | ------------------------- | -------------------------------------------------------------------- |
  | 1   | Team, existing projects (default) | “With my team”, at least one scanned or added project   | Their history, shared with the team | A · Team read             | First read call                                                      |
  | 2   | Joined from an invite             | Chose an invite on Setup choice, or joined by link      | The team’s library                  | A · Team read             | First read call                                                      |
  | 3   | Just for me, existing projects    | “Just for me”, at least one scanned or added project    | Their own history                   | B · Solo read             | First read call                                                      |
  | 4   | New project created in onboarding | Every selected project was made with “Create a project” | Nothing yet                         | C · Write                 | First write lands in the project; pill reads “Saved to your library” |
  | 5   | Sharing off for every type        | All three toggles off on the sharing step               | Nothing reachable                   | D · Connection            | First call of any kind                                               |
  | 6   | No agent connected                | “Skip” on Connect agents                                | n/a                                 | None: the step is skipped | n/a; “Run your first prompt” stays open on the Home checklist        |

  If more than one applies, the lower row wins: 6, then 5, then 4, then 3 or 2, then 1. A mix of created and existing projects counts as existing (row 1 or 3).

  | Set            | Prompt 1                                                                                 | Prompt 2                                                                    | Prompt 3                                                                          |
  | -------------- | ---------------------------------------------------------------------------------------- | --------------------------------------------------------------------------- | --------------------------------------------------------------------------------- |
  | A · Team read  | Use Thencee to find what my teammates decided about auth, then follow it in this change. | Use Thencee to run our team’s review skill on my diff.                      | Use Thencee to read the latest session on checkout and tell me what’s left to do. |
  | B · Solo read  | Use Thencee to find what I decided about auth, then follow it in this change.            | Use Thencee to run my review skill on my diff.                              | Use Thencee to read my latest session on checkout and tell me what’s left to do.  |
  | C · Write      | Use Thencee to save a memory about the tools and versions this project uses.             | Use Thencee to save a memory about an important decision from this session. | Use Thencee to save a memory about a reusable practice we discovered.             |
  | D · Connection | Use Thencee to list the projects I’m connected to.                                       | Use Thencee to check that you can reach my library.                         | (none)                                                                            |

- **Decided (2026-12-09):** For a new, empty project the prompt asks the agent to add something, because there is nothing to retrieve. The write is what proves the agent is connected and the call reached Thencee.
- **Assumed:** the prompt wording, the tie-break order, and that a “Just for me” account sees “Finish setup” on this step since it has no Invite step.
- **Assumed:** sets A and B name real topics (“auth”, “checkout”). They should be filled from the person’s own library where possible, or fall back to wording with no topic, so the prompt never asks for something that is not there.
- **Gap:** each row needs its own detection signal (first read, first write, first call of any kind). None exists today; see the next line.
- **Gap:** The designs list nine agents. Only Claude Code and Codex have any connect or docs handling in the app; the others exist only on the marketing site. The “Set up” action for the others has no destination.
- **Gap:** “Waiting for your agent” on Try a prompt needs a signal that an agent made its first request. The hosted MCP token table has no last-used field, and the local connector’s `first_request` fires on the connect request, not on a tool call.

## Invite

- **Decided (2026-12-09):** Inviting is one block on one screen, in the style of a message composer. The top is a large email area; the bottom bar has the project selector on the left and “Copy link” and “Send invite” on the right. The “Invited” list sits under the block. There is no invite dialog, no per-project “Invite teammate” row and no visible link field. **Gap:** today the step lists projects, and each opens an “Invite member” dialog.
- **Decided (2026-12-09):** The email area is focused when the screen opens, so typing works straight away.
- **Decided (2026-12-09):** Several emails are separated by commas. Each one turns into a pill with a cross to remove it once the comma is typed. One press sends them all. The placeholder reads “Add emails, separated by commas”.
- **Decided (2026-12-09):** The link is secondary: a “Copy link” button in the bar, beside “Send invite”.
- States designed (15, at 1160×800 and 1440×900): empty and focused, typing, one email, several emails, invalid email, already invited, sending, invited, several invited, couldn’t send, project selector open, one project, link copied, couldn’t copy, link only.
- **Decided (2026-12-09):** “Send invite” is dimmed and disabled while the area is empty or holds a bad email. Once there is at least one complete email it becomes active and switches to the light primary style, the same as “Finish setup”.
- **Assumed:** with several emails the button counts them (“Send 3 invites”).
- **Assumed:** a bad or already-invited email shows as a red pill, with a toast naming it (“sam@acme isn’t a full email address.”, “maya@acme.com is already invited.”). Nothing is sent until it is removed or fixed.
- **Assumed:** while sending, the button reads “Sending”, the pills dim and nothing can be pressed twice. Sent emails leave the field and join “Invited”, newest first. A failed send keeps the pills and shows a toast, “Couldn’t send the invites.” with “Try again”.
- **Assumed:** the project selector opens a menu with “All projects” first, then each project, with a check on the current choice. It picks all or one, not a subset. “All projects” means the projects picked earlier in onboarding. **Gap:** today an invite is for one project at a time.
- **Assumed:** “Copy link” becomes a green “Link copied” for a moment. If copying fails, a toast shows the link so it can be selected by hand.
- **Assumed:** on a server that cannot send email, the email area is replaced by the link itself, marked “Invite link · One use · Expires in 24 hours”, and “Send invite” is removed. Checked today’s wording: “Email is unavailable. Share a one-use link that expires in 24 hours.”
- **Assumed:** “Finish setup” is enabled in every state. Inviting nobody is allowed; “Invite a teammate” then stays open on the Home checklist.
- **Assumed:** the “Invited” list has no remove or resend action in onboarding. At 1160×800 four rows fit above the footer; past that the list scrolls inside its block.

## Errors

- **Decided (2026-12-09):** Errors show as a toast at the bottom left of the onboarding side, not as red text under a field or beside a button. The toast has a warning icon, the message, and an action (“Try again”) when the thing can be retried. Options compared: https://claude.ai/artifact/F3A7pEi6twaQzcd7chYSBk
- **Decided (2026-12-09):** This covers every error that was red text: sign-in (invalid email, wrong or expired code, invalid server address, couldn’t save connection), profile (name missing, couldn’t save), agents (couldn’t connect), invite (invalid email, already invited, couldn’t send, couldn’t copy) and the location screen’s “still not found”.
- **Decided (2026-12-11):** the cause keeps a red cue while its toast shows: a red outline on the bad field (the sign-in email, the server address and Profile’s Name) and the red email pill on Invite. The outline goes when the toast goes or the field is edited. **Assumed:** on a failed agent row the “Retry” button stays on the row.
- **Decided (2026-12-11):** a toast for a failed action that holds up the step stays until “Try again” works or something on the step changes: profile not saved, setup choice not saved, invite not joined, projects not checked, folder not made. **Assumed:** any other failed-action toast leaves after a few seconds or when its action is pressed. A toast for bad input stays until the input is fixed.
- **Assumed:** one toast at a time; a new one replaces the old.
- **Decided (2026-12-09):** The toast sits in the footer row, straight after the back button and before the main button, so it never covers content. On Profile, which has no back button, it sits at the left of the footer row. On Sign in and Location, which have no footer buttons, it sits at the bottom left of the panel, above the terms line. A message too long for the row is shortened, not wrapped.
- Not toasts: the “Sharing is off” callout (a warning about the whole step), the sync and agent status pills, and the full-screen sign-in problem states (can’t reach server, no sign-in methods, Keychain).

## Background sync modal and join link

- **Decided (2026-12-09):** The background sync modal’s heading is “Always have the latest from your team?”. For a “Just for me” account it reads “Always have the latest in every agent?”, since there is no team. **Assumed:** for that account the second benefit line reads “Every agent gets your latest work” in place of “Shared updates sync without opening Thencee”.
- **Assumed:** the background sync modal has five states: ask, turning on (“Turning on…”, both buttons disabled), “Allow Thencee in System Settings” when macOS has Thencee’s login item switched off (three steps and an “Open System Settings” button, in the same modal), couldn’t turn on (a toast with “Try again”; the modal stays), and turned on (the modal closes and a toast says “Background sync is on.”). “Not now” closes the modal and leaves “Turn on background sync” open on the checklist. **Gap:** today the denied case is a full page, “Background sync is off”.
- **Decided (2026-12-09):** an invite link (`orka://join`) opened in the middle of onboarding shows a “Join acme-web?” dialog over the step the person is on. “Join” takes them to Connect agents, the same as a detected invite; they skip projects, sharing and the Invite step. “Cancel” returns them to the step with nothing lost. **Gap:** today onboarding is replaced by the app shell behind the dialog.
- **Decided (2026-12-09):** An emailed invite works for whichever account opens its link, the same as a copied link. There is one failure dialog, “This invite has expired” (back to setup). The “This invite is for another email” state is removed. Invites are still detected automatically when the sign-in email matches. **Gap:** check that the server does not reject a join when the emails differ.
- The section was approved on 2026-12-09 with the frames as drawn.

## Modals

- **Decided (2026-12-09):** Small modals over a step share one format, set by Pratham on “Join link · 02 Joining”: 360 wide, a centred icon tile, a centred title and one or two lines, then full-width buttons stacked with the main one on top. Each has its own icon: join (user-plus), invite expired (timer-off), create a project (folder-plus).
- The background sync modal on Home keeps its own wider two-column layout.

## Home checklist and background sync

- **Decided:** Checklist steps: Run your first prompt, Turn on background sync, Invite a teammate, Connect a GitHub repo, Try a teammate’s skill (locked until a teammate shares one), Connect a second agent.
- **Decided:** To-do steps come first; finished steps sink to the bottom. Every step has a short button. Progress is a ring with a count.
- **Assumed:** “Turn on” in the background sync modal also turns on open at login and the menu bar item, changeable in Settings.

## Copy

- **Decided:** Step headings ask a question; buttons name the next step; no “we”; “library” for the set of memories, skills and sessions (plans are being removed); “agent” for Claude Code, Codex and the rest; “teammate”, not “member”. Full rules are in the `thencee-ux-copy` skill.
- **Decided (2026-12-09):** The positioning in onboarding copy is the knowledge factory, not multiplayer: work goes in, team knowledge comes out and is reused. Copy does not lead with alignment (“on the same page”). The sign-in headline is “Knowledge factory for your agents and teams”.
- **Decided (2026-12-09):** Agents and people are one team. “Your team” means both, and copy does not set them against each other. Right-panel headlines written before this date still need a pass.
- **Decided:** The left side of every split screen is built as header, content and footer in a vertical stack, so content cannot drift. Centred blocks (sign in, startup) are centred by the layout, not by position.
- **Decided:** Where the app’s existing strings differ, the onboarding wording wins and the app is updated to match.
- **Decided:** The product name in the UI is Thencee.

## Telemetry

- **Decided (2026-12-09):** Onboarding records everything clickable, through the app’s existing product event catalogue (`apps/mac/src-tauri/src/product-events.txt`), which reaches PostHog through the managed service. Self-hosted servers keep capture off, as today.
- What is recorded: each step shown, completed and skipped, with time on step; every button press, menu choice, toggle and selector change on every onboarding screen and modal; every toast shown, by error kind; the choices made (team or solo, project count bucket, created or scanned, sharing mode per type, which agents, prompt set A to D, invite count bucket); and onboarding finished.
- What is never recorded: emails, names, company, folder paths, project names, prompt text, invite links or tokens, server addresses. Counts use buckets (zero, one, several). This follows `docs/security-model.md`.
- **Gap:** today’s catalogue has 10 onboarding events tied to the old step names; they are replaced. Each new event name and its allowed values must be added to the catalogue before the renderer can send it.

## Build and delivery

- **Decided (2026-12-09):** The new onboarding replaces the old code in place. Whatever the new flow drops is deleted in the same work: the sync step, the invite dialog launcher in onboarding, password and magic-link sign-in screens, “Set up later” and “Resume setup”, the full-page “Background sync is off”.
- **Decided (2026-12-09):** The build includes the server changes the designs need (in `orka-api`, with the server snapshot in this repo refreshed after), not stubs.
- **Decided (2026-12-09):** One PR per section, stacked in order, each opened ready for review. Nothing is merged by the builder.
- **Decided (2026-12-09):** A screen is done when every state frame, at 1160×800 and at 1440×900, has been captured from the running app and compared with its Figma frame. Frame names and node IDs are in `onboarding-2-frames.md`.
- **Decided (2026-12-09):** Only designed screens are built. Not designed, and left as the app has them today: the Home sync panel’s detail for “Needs attention”, the other Home checklist states (steps ticked, locked step unlocking, all done), the Welcome screen’s states, and the invited person’s Home.

## Open questions

- Can someone accept several invites at once, and can they also start their own project in the same pass?
- Is the thing you are invited to called a project, a team or a workspace?
