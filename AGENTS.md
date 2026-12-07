# Working in this repository

Orka is an alpha macOS desktop app with a React renderer in `apps/mac/src` and native Rust in `apps/mac/src-tauri/src`. The [architecture](docs/architecture.md) maps the boundaries. Use the documented procedures to update the checksummed [server snapshot](server/README.md#source-updates) and [client protocol](docs/development.md#updating-the-shared-protocol).

## Engineering skills

Maintainers install Orka engineering skills locally in `.agents/skills/` or `.claude/skills/`. Start with `orka` and `orka-code-quality`. Use `orka-design` for desktop UI, `orka-issue-investigate` for issues, `orka-pr-review-test` and `orka-pr-polish` for PRs, `orka-pr-screenshots` for visual evidence, and `orka-verify-sync-queue` for background queue changes. Use `superorka` for an end-to-end run. For an Orka Cloud workflow, load the accepted published skill files and applicable references at their exact revisions. For a PR, pin the live target branch tip, comparison base and head before review. Recheck the pins before delivery.

In a fresh clone or when a skill is missing, follow [CONTRIBUTING.md](CONTRIBUTING.md), [development](docs/development.md), and [verification](docs/verification.md). For desktop UI, use the [design gate](docs/design-system/design-gate.md) and [style guide](docs/design-system/style-guide.md).

## Before handing off

Run the checks that cover the change and report which ran. Browser fixtures simulate the native bridge. Exercise Keychain, filesystem, sync, and window behavior with native evidence. Cover applicable loading, failure, retry, permission, long-content and compact-window states. Preserve unrelated edits and keep credentials, private data, logs and plans out of commits.
