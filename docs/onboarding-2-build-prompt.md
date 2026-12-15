# Onboarding 2.0 build prompt

Paste the block below into a new session opened at the `orka-public` repo root. The first line sets the goal; the rest is the brief.

```text
/goal Thencee's new onboarding fully replaces the old one in the Mac app: every frame in docs/onboarding-2-frames.md (93 states at 1160×800 and again at 1440×900) has a capture from the running app that matches its Figma frame, every unchecked box in docs/onboarding-2-testing.md is ticked or carries a written reason, the server changes it needs are in PRs on orka-api, the old onboarding code is deleted, all repo checks pass, and each milestone is an open, ready-for-review PR.

You are rebuilding the onboarding of the Mac app in this repo (apps/mac, Tauri + React) from approved Figma designs. The product is being renamed from Orka to Thencee; the UI says Thencee. The designs are final and were approved by Pratham, the designer. Your job is to make the app match them exactly and make every state reachable and real.

## Read these first, in this order

1. docs/onboarding-2-scope.md: every decision, marked Decided, Assumed or Gap. Decided is binding. Assumed is the default to build. Gap means the app or server can't do it today, so it is work for you.
2. docs/onboarding-2-testing.md: the acceptance checklist. It is also your definition of done.
3. docs/onboarding-2-frames.md: every frame with its Figma node ID at both sizes.
4. CONTRIBUTING.md, eslint.config.js, scripts/lint-rules.js, docs/design-system/components.md.
5. The Figma file itself (key V7AcewFmfBi9bDAq9M4P3q, page "Onboarding 2.O"), through the Figma MCP. Load the figma-design-to-code skill before get_design_context.

When they disagree: the Figma frame wins on anything visual (position, size, spacing, colour, type, copy). The scope file wins on behaviour. The states sections win over the happy flow. If a frame and a Decided line truly conflict, stop that item, note it, and carry on with the rest.

## What exists today

- Old onboarding: apps/mac/src/components/onboarding/ (model.ts, use-onboarding.ts, onboarding.tsx, recovery-step.tsx, profile-step.tsx, onboarding.css) and apps/mac/src-tauri/src/onboarding.rs plus onboarding/discovery.rs and install.rs. Mounted from apps/mac/src/app.tsx.
- Sign-in: components/account/ (sign-in-form, sign-in-entry, pending-sign-in, self-hosted-connection, auth-recovery) and src-tauri/src/auth.rs.
- Sync status chip and panel: components/sync/. Agent connections: src-tauri/src/plugin_connection.rs, components/settings/settings-plugin-connections.tsx. Invites: components/projects/project-invite-dialog.tsx. Background sync: background_agent in src-tauri/src/commands.rs.
- Tokens: apps/mac/src/design-system.css. Shared components: apps/mac/src/components/ui/ (button, switch, modal, toasts, text-field and others). Dark theme only.
- Tests: Playwright in tests/ui (onboarding.spec.ts has a fixture that mocks the Tauri bridge, at 1160×800), Vitest in apps/mac/src, tsx tests in tests/.
- Product events: apps/mac/src-tauri/src/product-events.txt is the allow-list; docs/security-model.md says what may be recorded.
- Server: the Go snapshot in server/internal/server/ is current. The canonical source is the orka-api repo (github.com/whysosaket/orka-api), checked out beside this repo and about a month stale.

Verify each of these before relying on it; they were read on 2026-12-09.

## How to work

Branch from the latest origin/main (the checkout may be on another branch; leave that branch alone). Build in milestones, one PR each, stacked in this order. Do not start a milestone until the one before it passes its own checks.

0. Foundation. The two-panel shell (left interacts, right is that step's visual), step dots, footer row, the toast in the footer row, the small modal format, the sync pill, window minimum 1160×800, the new step model with resume after quit, the telemetry helper, and the capture harness described below.
1. Startup, location and sign in. Remove password and magic-link sign-in.
2. Profile and setup choice, including "Invites found".
3. Projects, including "Create a project" and "Project created".
4. Sharing.
5. Sync as a pill, not a step. Remove the sync step.
6. Connect agents and Try a prompt, with the four prompt sets and their scenario rules from the scope file.
7. Invite team.
8. Welcome, Home first run, the background sync modal, and the join link over onboarding.
9. Removal. Delete everything the new flow drops (listed under "Build and delivery" in the scope file), the old event names, and tests that only covered deleted screens.

At the start, write a gap ledger from every Gap line in the scope file: what is missing, which repo it lives in, which milestone needs it. Keep it current in the PR descriptions.

Reuse the tokens and shared components. If a frame needs a value no token has, add the token and say so in the PR; never write a raw colour. Add a shared component only when two screens need it. The right-panel visuals are abstract: build them in code where they are simple shapes, export them from Figma where they are not, and say which in the PR.

Follow the repo's rules: native calls only through invoke in platform/product-command.ts with names registered in native-command.ts; the feature-folder import boundaries in eslint.config.js; no error-text matching; synthetic fixtures only.

## Server changes

Build them; do not stub. In orka-api: fetch the latest main, branch, make the change, open a PR. Then refresh the snapshot in this repo the way server/README.md describes, so the app PR is tested against the real change. The scope file's Gap lines are the list. The main ones: finding pending invites for the signed-in email, sending several emails and "all projects" in one invite action, joining by link regardless of which email is signed in, a signal for an agent's first read, first write and first call of any kind, and whatever sharing-per-type needs. Keep self-hosted servers working: a server without a new capability must get a designed fallback state, not a broken screen.

## Pixel check

A screen is not done until this passes for every one of its frames at both sizes.

1. Extend the Playwright fixture so each state in docs/onboarding-2-frames.md can be opened by name, at 1160×800 and at 1440×900, with the sample data the frame shows.
2. Export the Figma frame at 1x by node ID. Capture the app at device scale 1.
3. Compare. Fix every difference in position, size, spacing, radius, colour, type size and weight, line breaks and copy. Elements must land within 1px. Font smoothing is the only allowed difference.
4. Save the pairs. Each PR shows before and after for its frames (use the orka-pr-screenshots skill).

Also run the real app once per milestone (not only the mocked fixture) and walk the happy path for that milestone end to end.

## Telemetry

Record everything clickable, as the scope file's Telemetry section says: step shown, completed and skipped with time on step; every button, menu choice, toggle and selector; every toast by error kind; the choices made; onboarding finished. Add each event name and its allowed values to product-events.txt first. Never send emails, names, paths, project names, prompt text, links, tokens or server addresses; use buckets for counts. Nothing is sent on self-hosted servers.

## Out of scope

Build only what has a frame. Leave as the app has them today: the Home sync panel's detail for "Needs attention", Home checklist states beyond first run and sharing off, Welcome states beyond its one frame, the invited person's Home. No light theme. No sizes below 1160×800. List each of these as a follow-up in the last PR.

## Git and PRs

Commit as you go. Push your branches and open each milestone's PR ready for review once its checks pass. Never merge, and never push to main.

No AI traces in anything you publish: no Co-Authored-By or session trailers, no "Generated with" footers, no attribution comments, no branch names starting with claude/, no bot-style PR comments. Before calling a PR ready, re-fetch its body, commits and branch name and check. Use the repo's PR template (Change, Verification, Data and compatibility).

Before each PR: npm run check:repository, lint, format:check, typecheck, test, test:ui, and native:test when Rust changed. Report a check you could not run as not run.

## When to stop and ask

Carry on through ordinary obstacles. Stop only for: a Decided line that cannot be built as written; a server change that would break existing clients or stored data; anything that needs a secret or access you don't have (say exactly what); a frame that contradicts another frame. Ask one question, with your recommendation, and keep working on everything that doesn't depend on the answer.

## Final report

Per milestone: PR link, frames matched out of frames listed, checklist boxes ticked, what was not verified and why. Then the gap ledger with what is closed and what is left, and the follow-up list.
```

## Decisions this prompt rests on

Settled with Pratham on 2026-12-09; all are logged in `onboarding-2-scope.md`.

| Question                 | Answer                                                                |
| ------------------------ | --------------------------------------------------------------------- |
| Server gaps              | Build the server changes too                                          |
| Delivery                 | One branch, a PR per section, stacked                                 |
| Pixel check              | Every state, both sizes                                               |
| Old code                 | Replaced in place                                                     |
| Telemetry                | Everything clickable, through the existing event catalogue to PostHog |
| Toast position           | In the footer row                                                     |
| Emailed invites          | Anyone with the link can join                                         |
| PRs                      | Opened ready for review; never merged by the builder                  |
| "Set up" on other agents | Copies a setup prompt                                                 |
| GitHub sign-in           | Stays                                                                 |
| Password-only servers    | Show "No sign-in methods"                                             |
| After joining            | Connect agents                                                        |
| Undesigned screens       | Not built                                                             |
| Minimum window           | 1160×800                                                              |
| Create a project         | Approved as a Thencee modal                                           |
| orka-api                 | Updated, branched, PRs opened there                                   |
