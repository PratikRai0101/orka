# Architecture

- `apps/mac/src` renders the React interface and calls native commands through the Tauri bridge. The [design system](design-system/style-guide.md) governs the desktop.
- `apps/mac/src-tauri/src` owns indexing, SQLite state, Keychain authentication, import and export, background synchronization, and native windows and packaging. It owns the sync loop.
- `vendor/` supplies the checksummed desktop client protocol. Use the [protocol update procedure](development.md#updating-the-shared-protocol). The public [server snapshot](../server/README.md#source-updates) is a separate workspace and reviewed export of the canonical backend. Cloud and self-hosted deployments share desktop contracts.
- [The Orka plugin](../plugins/orka/README.md) exposes user-facing context and sharing operations through the desktop broker.

## Data flow

The native daemon indexes selected categories and uses a persistent outbox and project cursor to resume synchronization. Viewing a resource from the separate private local catalog does not queue publication. Share and pull operations follow current server authorization and the user’s settings. See [the security model](security-model.md) and [governed sharing](governed-sharing.md).

## Locks

The app, the sync daemon and assistants' tools coordinate through file locks in Orka's data folder. A project's sync holds the workspace shared and that project's lock, so work on other projects continues beside it. An account-wide sync, and a change of account or service, hold the whole workspace. Assistants' tools take only the lock their local work needs and wait a few seconds for it. Tools that the service answers take none. A refresh of the local catalog holds SQLite's write lock while it scans, so only skill scans, which are short, run beside other projects' syncs. The order in which an operation takes the locks, and when it may hold one across a request to the service, is documented beside them in `projects.rs`.

## Project lifecycle

Local and shared resource identities remain separately scoped to the account, service and project. Disconnecting a source retains local files and shared history. It can remove hook entries that Orka can verify belong to the disconnecting profile, while keeping the hook files on disk. A folder that a connected source still uses keeps its hooks. The [usage guide](usage.md) describes connecting, sharing and reviewing changes.

## Native modules

Entry points and commands live in the Tauri workspace. Keep account and project workflows in their dedicated hooks and use the shared command bridge rather than calling Tauri from feature components. Test native contracts with [the applicable checks](verification.md).

## Sync engine boundary

The desktop and thencee link `orka-core` for portable paths, digests and repository identity, and `orka-sync` for blob verification and versioned skill approval. The crates live under [the desktop Cargo workspace](../apps/mac/src-tauri/crates). The optional thencee companion also runs the desktop's native project cycle against an isolated cache with a scoped CLI credential. The companion is a separate process and uses the linked checkout's operation lock. The lightweight CLI can refresh a checkout independently through its receiver.

Desktop engine modules reach the app through `host.rs`. Each desktop entry point registers a host and sets the data folders before any data access: the base folder and the folder of its profile. Data access fails until the profile's folder is set, so a host that sets only the base folder cannot read the default profile's data by mistake. Tests have no entry point and use `ORKA_TEST_HOME`. The host supplies bearer tokens, account change and usage hooks, update state, the profile name, the executable that hooks call, service capabilities and the signed-in user. Requests from an assistant pass their connection as a `host::AssistantConnection`, so the engine can check that the app still approves it. Long-running engine commands report progress through callbacks and run on tokio. The app's Tauri commands for engine functions live in `engine_commands.rs`.

[The engine boundary check](../scripts/check-engine-boundary.ts) lists the engine and desktop modules. Engine code may not use Tauri or a desktop module such as `commands`. Run it with `bun run check:engine-boundary`.

The thencee companion is the desktop crate in `apps/mac/src-tauri` built without its default `desktop` feature, with `cargo build --no-default-features`, so it needs no GUI libraries. Declare a new desktop module in `main.rs` with `#[cfg(feature = "desktop")]`, as the boundary check requires, and make a dependency that only the app uses optional under that feature. The [Linux desktop workflow](../.github/workflows/desktop-linux.yml) builds the engine on Ubuntu 22.04 and runs [the Linux binary check](../scripts/check-linux-binary.sh) on it.
