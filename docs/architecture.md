# Architecture

- `apps/mac/src` renders the React interface and calls native commands through the Tauri bridge. The [design system](design-system/style-guide.md) governs the desktop.
- `apps/mac/src-tauri/src` owns indexing, SQLite state, Keychain authentication, import and export, background synchronization, and native windows and packaging. It owns the sync loop.
- `vendor/` supplies the checksummed desktop client protocol. Use the [protocol update procedure](development.md#updating-the-shared-protocol). The public [server snapshot](../server/README.md#source-updates) is a separate workspace and reviewed export of the canonical backend. Cloud and self-hosted deployments share desktop contracts.
- [The Orka plugin](../plugins/orka/README.md) exposes user-facing context and sharing operations through the desktop broker.

## Data flow

The native daemon indexes selected categories and uses a persistent outbox and project cursor to resume synchronization. Viewing a resource from the separate private local catalog does not queue publication. Share and pull operations follow current server authorization and the user’s settings. See [the security model](security-model.md) and [governed sharing](governed-sharing.md).

## Project lifecycle

Local and shared resource identities remain separately scoped to the account, service and project. Disconnecting a source retains local files and shared history. The [usage guide](usage.md) describes connecting, sharing and reviewing changes.

## Native modules

Entry points and commands live in the Tauri workspace. Keep account and project workflows in their dedicated hooks and use the shared command bridge rather than calling Tauri from feature components. Test native contracts with [the applicable checks](verification.md).
