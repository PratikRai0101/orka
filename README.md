<p align="center">
  <img src="apps/mac/src-tauri/icons/128x128@2x.png" width="88" height="88" alt="Orka app icon">
</p>

<h1 align="center">Orka</h1>

<p align="center"><strong>Shared context for Codex and Claude Code.</strong></p>

<p align="center">
  <a href="https://github.com/whysosaket/orka/releases"><img src="https://img.shields.io/github/v/release/whysosaket/orka?include_prereleases&amp;filter=v*&amp;sort=semver&amp;label=desktop&amp;color=5266b8" alt="Latest desktop release, including alphas"></a>
  <a href="https://github.com/whysosaket/orka/actions/workflows/ci.yml"><img src="https://github.com/whysosaket/orka/actions/workflows/ci.yml/badge.svg?branch=main" alt="Checks on main"></a>
  <a href="https://github.com/whysosaket/orka/releases"><img src="https://img.shields.io/badge/macOS-12%2B-555555" alt="macOS 12 or later"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-GPLv3-555555" alt="GPLv3 license"></a>
</p>

<p align="center">
  <a href="https://tryorka.ai/download"><strong>Download for macOS</strong></a> ·
  <a href="https://tryorka.ai/">Website</a> ·
  <a href="https://tryorka.ai/docs">Documentation</a>
</p>

Orka is an open-source macOS app that keeps project memories, skills, plans, and coding sessions in sync across your Macs and your team. Use Orka Cloud or your own Docker Compose server. Repository code stays in Git.

<p align="center">
  <a href="https://tryorka.ai/"><img src="docs/assets/orka-overview@2x.webp" width="860" alt="Animated demo of Claude Code creating a skill, Orka syncing it, and Codex using it"></a>
</p>

## What you can do

- **Share project knowledge.** Sync instructions, memories, complete skill folders, and plans with permissions and review.
- **Keep repositories together.** Group repositories into projects and [connect GitHub](docs/github-repositories.md) to clone them onto another Mac.
- **Continue the work.** Browse shared sessions, open them in their native app, or prepare a [handoff](plugins/orka/README.md#handoffs) between tools.
- **Stay in sync.** Run background sync, retry offline changes, and resolve conflicts.

<p align="center">
  <img src="docs/assets/product-tour@2x.webp" width="860" alt="Animated tour of shared memories, reusable team skills, and session handoffs in Orka">
</p>

## Get started

1. [Download the universal DMG](https://tryorka.ai/download), open it, and drag Orka into **Applications**. Supports Apple Silicon and Intel Macs.
2. Open Orka and choose **Orka Cloud** or **Connect to your server**.
3. Create or join a project, connect a local folder, and choose what to share.

Memories and skills default to **Share automatically** when you create or join a project. Plans and sessions default to **Only when asked**. Settings save each sharing choice as soon as you select it. See [sharing controls](docs/selective-sharing.md) and the [data and security model](docs/security-model.md). ENV sharing is currently disabled in the desktop UI.

Orka is **alpha software**. Native session synchronization has the limits described in [session compatibility](docs/session-compatibility.md).

## Self-host

Run the server with Docker Compose, Git, and OpenSSL. No Orka Cloud account is required. To try it on this computer:

```sh
git clone https://github.com/whysosaket/orka.git
cd orka/server
sh ./orka-server setup --local --email you@example.com
sh ./orka-server credentials
```

Use your email as the login name; no email is sent. In Orka, choose **Connect to your server**, enter `http://127.0.0.1:8080`, and sign in with the displayed credentials. Local mode is accessible only on this computer.

Follow the [server guide](server/README.md) for prerequisites, [team hosting over HTTPS](server/README.md#run-a-server-for-your-team), [image-based installation](server/README.md#operator-releases), backups, and upgrades.

## Develop

On macOS, install Node.js 24+, jq, Rust, Apple's Command Line Tools, and hk 2.15+ (`brew install hk`). Install the pinned Bun build with `scripts/install-bun.sh ~/.bun/bin`. `bun install` installs the Git hooks:

```sh
git clone https://github.com/whysosaket/orka.git
cd orka
bun install
bun run dev:profile
```

`scripts/ci-checks.sh` runs the same repository, lint, format, type, unit test and build checks as CI. The pre-push hook runs those checks without the CI runner time limits. `bun run dev` serves the interface in a browser; open `/onboarding-preview.html` there for the onboarding preview. The workspace and native features require Tauri. Build the app and DMG with `bun run mac`.

[Development guide](docs/development.md) · [Contributing and checks](CONTRIBUTING.md) · [Architecture](docs/architecture.md) · [Manual builds](docs/manual-builds.md) · [Plugins](plugins/orka/README.md)

---

[GNU GPL version 3 only](LICENSE) · [Contributors](AUTHORS.md) · [License notices](THIRD_PARTY_NOTICES.md) · [Report a vulnerability](SECURITY.md)
