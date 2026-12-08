# Dependency security

Checks and Security checks run on pull requests and pushes to `main`. The Security workflow audits production JavaScript dependencies, runs RustSec, and scans Git history for secrets. Version-update automation remains paused at `.github/dependabot.yml.disabled`. Actions use immutable commit pins and Gitleaks is checksum verified. See [manual builds](manual-builds.md) for the build policy.

## JavaScript snapshot review: 30 October 2026

The public snapshot updates `zod` to 4.6.7 and `postcss-selector-parser` to 6.1.5 within the existing dependency ranges. The full `npm audit` reports zero known vulnerabilities at snapshot preparation. Re-run the audit when evaluating later releases; this result is specific to the lockfile and advisory database at that time.

Tailwind remains on 3.4 to preserve the macOS 12 WebView baseline. The desktop ships compiled CSS rather than the Tailwind compiler. Treat external source and build configuration as untrusted, and keep pull-request jobs bounded and free of signing credentials.

## JavaScript alert remediation: 16 November 2026

The server workspace uses ESLint 10.15.0 and minimatch 11.0.8 to address
[GHSA-g3hv-75wg-m249](https://github.com/advisories/GHSA-g3hv-75wg-m249),
with a narrowly scoped `@typescript-eslint/typescript-estree` override. The
desktop workspace lints with `bun lint` and no longer installs ESLint.

The independent `server/` workspace also locks Hono 4.13.19 and
`@hono/node-server` 2.1.8, covering the
[Hono 4.13.16 security fixes](https://github.com/honojs/hono/releases/tag/v4.13.16)
and the [node-server request-path fix](https://github.com/honojs/node-server/security/advisories/GHSA-jpvv-r467-5p4w).
These packages are development dependencies of the MCP SDK; the production
server remains a Go executable. Full `npm audit`, including development
dependencies, reports zero vulnerabilities for both updated lockfiles on this date.

## Rust dependencies

The snapshot updates Tokio to 1.53.3 and requires zip 9.0.5 or later in the 9.x series for [GHSA-m665-v7pm-7grj](https://github.com/advisories/GHSA-m665-v7pm-7grj). Run `cargo audit --file apps/mac/src-tauri/Cargo.lock` against the current advisory database. GitHub dependency alerts supplement RustSec because their advisory databases can differ. Maintenance and platform-specific warnings remain visible in the Security workflow. Orka currently supports macOS; Linux desktop support needs its own dependency and compatibility review.

The Security workflow ignores two advisories, `RUSTSEC-2026-0387` and `RUSTSEC-2026-0620`. Any other vulnerability finding fails the audit.

### Upstream limitation: glib on Linux

[GHSA-wrw7-89jp-8q8g / RUSTSEC-2024-0429](https://rustsec.org/advisories/RUSTSEC-2024-0429.html)
affects the locked glib 0.18.5; the patched range starts at 0.20.0. Tauri's Linux
GTK 0.18 dependency requires glib 0.18, so a compatible lockfile update cannot
select the patched version. As of 16 November 2026, the
[upstream Wry GTK upgrade](https://github.com/tauri-apps/wry/pull/1843) remains
pending. Keep the Dependabot alert open until a compatible upstream fix is available.

The affected crate is absent from both supported macOS dependency graphs. Verify
this after Tauri/platform changes with `cargo tree --locked --manifest-path
apps/mac/src-tauri/Cargo.toml -i glib --target aarch64-apple-darwin` and the same
command with `--target x86_64-apple-darwin`; both currently report nothing to print.
This platform assessment does not claim the locked crate is patched or add an
audit exception.

### Scoped exception: RUSTSEC-2026-0387

The unfiltered audit reports [RUSTSEC-2026-0387](https://rustsec.org/advisories/RUSTSEC-2026-0387.html) through `age 0.12.1 → p256/hpke → elliptic-curve → crypto-bigint 0.5.5`. The advisory lists a fix in crypto-bigint 0.7.6, outside this dependency chain's compatible version range. The unfiltered Rust audit is not clean.

In the reviewed desktop, `env/crypto.rs` generates and parses `age::x25519::Identity` and `age::x25519::Recipient` explicitly. It does not construct age's P256-based `tag` or `tagpq` recipients, which bring in the affected dependency. ENV functionality is also currently disabled by the shared desktop feature flag. This is a reviewed call-path exception, not a claim that crypto-bigint has been patched.

Reassess the exception when updating age, changing recipient parsing or cryptography, enabling additional key types, or re-enabling ENV support. Remove it when a compatible upstream fix is available. Native encryption, signatures, recipient isolation, tampering, and protocol-fixture tests remain required.

### Scoped exception: RUSTSEC-2026-0620

[RUSTSEC-2026-0620](https://rustsec.org/advisories/RUSTSEC-2026-0620.html), published 29 November 2026, reports an arithmetic bug in curve25519-dalek's AVX-512 backend. The lockfile has curve25519-dalek 4.1.3 through `age 0.12.1 → x25519-dalek 2` and the direct `ed25519-dalek 2` dependency. The patched range starts at 5.1.0. age 0.12.1 requires curve25519-dalek `^4` and x25519-dalek `^2`, so a compatible lockfile update cannot select it.

In versions 4.0.0–4.1.3, the affected backend requires a nightly Rust build targeting x86_64. The binary selects that backend at runtime only if the CPU supports both `avx512ifma` and `avx512vl`. Orka's CI and release workflows use stable Rust, which excludes the affected backend from their builds. The advisory also states that x-only multiplication, which x25519-dalek uses, is unaffected.

Reassess the exception if a workflow moves to nightly Rust or sets `curve25519_dalek_backend`. Remove it when age supports curve25519-dalek 5.1 or later, and upgrade ed25519-dalek to 3.x at the same time.
