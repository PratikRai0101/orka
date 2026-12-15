# Contributing to Orka

Discuss substantial behavior or protocol changes in an issue before implementing them. Small fixes can go directly to a pull request.

- Use the [desktop quickstart](README.md#develop), [local development guide](docs/development.md), and [architecture](docs/architecture.md). The self-hosted server has a [separate workspace](server/README.md#direct-compose-and-development).
- Run the applicable repository, lint, format, type, unit, browser, build and Rust checks in [Checks](.github/workflows/ci.yml). Use synthetic fixtures and isolated native homes where applicable. Describe the exact revision, the checks run, and the evidence limits in the PR. See [verification](docs/verification.md).
- For desktop UI, apply the [design gate](docs/design-system/design-gate.md) before designing and keep the [style guide](docs/design-system/style-guide.md) at hand.
- Reuse existing protocol schemas, native commands, hooks and shared components. Bind asynchronous results to the selected resource and revision, clear stale content and let failed reads retry. Explain new feature dependencies and lint exemptions in the PR.
- Preserve app identifiers, Keychain services, account storage and sync contracts. Include an explicit migration for an intentional compatibility change. Keep lockfiles committed and exclude credentials, database copies, logs, build outputs and native session history.

Use a minimal synthetic example when reporting a problem. Inspect attachments for private data and follow [SECURITY.md](SECURITY.md) for vulnerability reports or accidental exposure.
