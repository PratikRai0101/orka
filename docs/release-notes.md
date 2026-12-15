# Release notes

## Unreleased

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

Your Only me memories and skills now follow you to your other Macs. A memory
joins the context that hooks add to prompts in its project, marked **Only me**.
A skill installs into the repository you saved it from. Orka can't approve
scripts in Only me skills yet, so one with scripts that Mac hasn't run before
isn't installed there; the Sync panel notes it under **Up next**. The team's
items win over yours. Pausing **Allow read-only access via MCP** takes your
delivered items off your Macs, and signing out or switching accounts takes them
off that Mac. See [Only me items](usage.md#only-me-items).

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
