# Release notes

## 0.3.40

### Desktop and connections

- The Mac app is now named Thencee. The updater replaces the existing app in place.
- **Settings → Connections** shows how each assistant connects. More assistants
  can sign in through Hosted MCP when the service supports them. In the default
  profile, signing out or changing accounts or services also signs out supported
  assistants. A one-time notice gives you steps for any sign-out you need to finish.
- The same project picker is available during onboarding and when connecting a
  folder. Workspace refreshes are faster.

### Sessions, sync and privacy

- Share handoff links from larger local sessions and carry relevant context when
  opening a session in another assistant.
- Edits to project memory can queue for sync after an earlier upload settles.
  Disconnecting a folder removes the hooks the app installed for it.
- You can turn off desktop usage analytics in **Settings → Profile** on
  services that support it.

## 0.3.39

New Thencee Cloud connections use `api.thencee.com`. Installed profiles keep
their current service address and sign-in. Managed project invites work with
either API hostname. The app opens the Thencee website for terms and privacy,
and release checks reach the new endpoint.

Only me skills on your other Macs stay out of Git and team sharing in more
cases:

- When Orka takes a delivered skill off a Mac and the repository tracks only
  some of its files, Orka now removes the files it delivered, or keeps the whole
  copy out of Git and team sharing if you changed it. Before, those files stayed
  behind, where Git and team sharing could pick them up.
- A folder that becomes a repository after a skill arrives gets its Git ignore
  rule at Orka's next full sync, even if Orka can't reach the service. Before,
  that took up to 15 minutes, and some skills with accented names never got
  one.
- In a checkout whose Git folder is gone, such as a linked worktree whose
  repository moved, Orka holds back its skills only if it delivered Only me
  skills there. 0.3.37 held back every skill in such a checkout and listed them
  under **Needs you**.

See [Only me items](usage.md#only-me-items).

## 0.3.37

### New onboarding

Onboarding is rebuilt, from sign-in to your first Home screen. Its screens use
the name Thencee, which Orka is moving to.

- **Sign in** is one screen for new and returning people: continue with GitHub,
  or enter your email address and a 6-digit code. A self-hosted server that
  offers only passwords asks for your email address and password.
- **Profile** asks for your name, role and the agents you use. **Setup** lets
  you set up for a team or just for yourself, and shows invitations waiting for
  you.
- **Projects** lists the folders in your Claude Code and Codex history, most
  recent first. **Add a folder** adds one that isn't listed.
- **Sharing** sets Sessions, Skills and Memories separately: off, **Private
  cloud**, which keeps a private copy in your account, or **Team shared**.
  Sessions start private, and Skills and Memories start shared with the team.
- Sync starts when you continue from Sharing and keeps running while you
  finish. A pill in the header shows **Syncing**, **Synced**, **Offline** or
  **Needs attention**, and no sync problem blocks a step.
- **Connect agents** connects Claude Code and Codex on this Mac in one click,
  and Claude Code on the web and Codex cloud through your server's hosted
  address. Other agents offer **Set up** on a service with a Hosted MCP
  address, and read **Not on this server** otherwise. **Try a prompt** comes
  next.
- **Invite team** sends invitations to a list of email addresses, or copies an
  invite link.
- **Home** shows a setup checklist, and Orka offers to turn on background sync.
  An invite link opened during onboarding offers to join its project.

**Set up later** and the Sync panel's **Resume** for a paused setup are gone. If a project
from setup doesn't sync, choose **Sync now**. The smallest window is now
1160 × 800, up from 900 × 640.

### Only me on your other Macs

Your Only me memories and skills now follow you to your other Macs signed in to
the same account, for the projects each Mac has. A memory joins the context that
hooks add to prompts in its project, marked **Only me**. A skill installs into
the repository you saved it from, and Git ignores the copy. Orka doesn't share a
delivered copy with your team automatically. The team's items win over yours.
Pausing **Allow read-only access via MCP** takes your delivered items off your
Macs, and signing out or switching accounts takes them off that Mac. Skill
copies you changed stay. See
[Only me items](usage.md#only-me-items).

A session you share leaves out what hooks added, but not a reply in which the
assistant quotes an Only me memory. In a project where you use Only me memories,
keep Sessions on **Only when asked** under **Settings → General → Sharing**.

### Recent uploads

The Sync menu has a **Recent** tab with the latest upload of each item in your
projects, newest first, and what the service decided about it. It appears on
services that report those decisions.

### Changes from cloud connections

**Settings → Connections** lists the cloud assistant connections that changed
Team items. **Revert changes…** previews their changes, lets you choose which to
revert, and reports what was reverted and what was skipped. Project Owners and
Admins can do the same for every member under **Project settings → Members**.
This needs a service that offers connection reverts. On a self-hosted server,
it's the only place to revert them.

### Lists, menus and dialogs

- Resting the pointer on a row in Sessions, Plans, Memories or Skills opens its
  preview after 250 ms instead of 400 ms. Moving to another row moves the same
  preview.
- Hovering or focusing a row in Memories, Plans or Skills prepares it, so
  opening it shows its content without a loading state.
- Reviews, project activity and Settings show what they last loaded straight
  away while they refresh.
- Popovers open at once, menus and popovers fade out in 50 ms, and dialogs grow
  slightly as they fade in. With reduced motion, list highlights change at once.

### Fixes

- Assistants' Orka tools that the service answers now work while a sync runs.
  Tools that work on this Mac wait up to five seconds for the sync before
  answering busy, so listing and previewing memories, sessions and plans can
  still answer busy during a long sync.
- A [headless sync](usage.md#headless-sync) now sends new memories and skills
  that are shared automatically in the same run, so a single run, as in a CI
  job, publishes them. Before, they waited for a next run.
- An Only me plan, skill or Claude memory is no longer uploaded to the team
  when a teammate publishes an item at the same path. Before, Orka could upload
  it under the teammate's item.
- Operating-system files such as `.DS_Store`, `Thumbs.db` and `__MACOSX/` no
  longer count as part of a skill.

### Orka plugin

Orka includes plugin 0.3.6. Its skills now start with Hosted MCP, which Codex
and Claude Code use on Orka Cloud, and keep the local connector's steps for
assistants that connect through it.

On a self-hosted service with Hosted MCP turned on, Codex and Claude Code now
use the local connector unless the service lists them for Hosted MCP. Since
0.3.36, Orka set them up for a Hosted MCP sign-in that such a service refuses,
so they couldn't connect. Nothing changes on Orka Cloud.

To update an installed plugin, or switch it to the local connector, choose
**Update Orka Plugin** in **Settings → Connections**. While Orka runs from its
disk image, Settings asks you to move Orka to Applications and reopen it
first.

### Self-hosted server

The public server in `server/` is now the v0.7.36 backend.

### Updating

You can't roll back to 0.3.36 from the updater. Orka 0.3.37 delivers Only me
skills to your other Macs as Git-ignored copies, and 0.3.36 could share those
copies with your team. To use 0.3.36 again, first sign out of Orka 0.3.37,
which removes the delivered copies you haven't changed. Then delete any
delivered copies still in your repositories: each repository's
`.git/info/orka-only-me.json` lists them. Then restore a complete backup of
Orka's app data taken before you updated.

After the update, expect each shared session that held context from Orka's hooks
to upload once more, as a new revision without that context.

### Known issues

- Orka can't approve scripts in Only me skills yet, so your other Macs keep the
  version they have instead of installing one with new scripts. The Sync panel
  notes it under **Up next**.
- On Orka Cloud, the Claude Code on the web and Codex cloud rows in **Connect
  agents** read **Not on this server** until the service is updated. Claude
  Code and Codex on this Mac connect as usual.
- If you already use Orka's OpenCode integration, **Set up** for OpenCode during
  onboarding adds a second server, `thencee`, next to the existing `orka`.
- On a self-hosted service, Codex and Claude Code on this Mac use the local
  connector even with Hosted MCP turned on, and the Claude Code on the web and
  Codex cloud rows read **Not on this server**. Both need a service that lists
  them for Hosted MCP, which the server in `server/` doesn't yet.
- Orka offers 0.3.37 as an in-app update only after it's approved for release.
  Until then, install it from the DMG on GitHub.

## 0.3.36 and earlier

### Only me items

Private Cloud is now **Only me**: an audience you choose for an item, next to
sharing with your team. **Save as Only me…** replaces **Save to Private Cloud**,
and the Library marks saved items **Only me** in the Location filter and on each
row. An item the team already has offers **Save a private copy…**. On a service
that keeps Only me items in projects, a save is filed under its project, an
earlier save is filed the next time Orka syncs if exactly one project on this
Mac holds the item, and the project Owner can turn Only me saves off under
**Settings → Permissions**. An item saved as Only me isn't shared automatically,
and an item already waiting to be shared can't be saved as Only me. Inbox messages read **Only me** or
**Team** with the project name.

### Project sharing

Memories and Skills default to automatic sharing when you create or join a
project. Plans and Sessions default to **Only when asked**. Changes in
**Settings → General → Sharing** save on selection. Local browsing and
authorized incoming sync, including skill installation, continue with
**Only when asked**.

### Plans from Pi, OpenCode and Antigravity

Plans that teammates share from Pi, OpenCode and Antigravity now appear in
**Plans** and sync into `.orka/plans/`. This version reads them and does not
create them. If an earlier version showed a sync issue for one of these plans,
the next sync clears it.

### Local session storage

Browsing native sessions keeps a local index and reads the original transcript on demand. Orka saves a transcript snapshot when it needs exact bytes for sharing, an upload, or offline work. The desktop includes an [offline cleanup command](desktop-updates.md#reclaiming-old-session-snapshots) that reports reclaimable disk space before applying any changes.

### Devices

If you clear Orka’s local data or reinstall it, the same Mac now reuses its entry in Settings → Devices. If your Mac was first registered on an older version, the first reset after upgrading can leave two entries. Later resets reuse the new entry. On updated services, the older entry disappears from the list 30 days after its last sync.

With an updated service, you can see your computer name in your account’s Devices list. Other project members see “Mac”.
