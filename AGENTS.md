# Working in this repository

Orka is an alpha macOS desktop app that shares project context between Codex and Claude Code. Read [CONTRIBUTING.md](CONTRIBUTING.md) before changing anything: it has the setup, the checks to run and the change conventions. This file only tells you where guidance lives.

## Layout

- `apps/mac/src`: the React interface and design system.
- `apps/mac/src-tauri/src`: native Rust for indexing, local state, Keychain, sync and packaging.
- `server/`: a reviewed export of the backend. Follow the [source update procedure](server/README.md#source-updates). `npm run check:repository` verifies the files listed in `server/source-manifest.json`.
- `vendor/`: the checksummed protocol package. Follow the [protocol update procedure](docs/development.md#updating-the-shared-protocol) to update it.
- `plugins/orka`: the user-facing Codex and Claude integration.
- `docs/`: start with [architecture](docs/architecture.md), [development](docs/development.md) and [verification](docs/verification.md).

## Skills

Maintainers install engineering skills locally, for example in the Git-ignored `.claude/skills/` and `.agents/skills/` directories. Load `orka` first when it is available, then check for the skills relevant to your task.

A fresh clone relies on [CONTRIBUTING.md](CONTRIBUTING.md) and `docs/`. Use the same guidance whenever an individual skill is missing.

| Task                                  | Skill                                   |
| ------------------------------------- | --------------------------------------- |
| Any code change or review             | `orka`, then `orka-code-quality`        |
| Desktop interface work                | `orka-design`                           |
| Investigating an issue                | `orka-issue-investigate`                |
| Reviewing or polishing a pull request | `orka-pr-review-test`, `orka-pr-polish` |
| Before and after screenshots          | `orka-pr-screenshots`                   |
| A change to the background sync queue | `orka-verify-sync-queue`                |
| An end-to-end feature, fix or review  | `superorka`                             |

## Before you report a change as done

- Run the checks in CONTRIBUTING.md that apply to what you touched, and say which ones you ran and which you did not.
- Browser fixtures simulate the native bridge. They do not establish Keychain, filesystem, sync or window behavior; see [verification](docs/verification.md) for what each kind of check proves.
- Leave existing uncommitted work alone, and never commit credentials, database copies, logs, plans or anything under `.orka/`.
