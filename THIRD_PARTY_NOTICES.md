# Third-party notices

Orka's own source is licensed under the [GNU General Public License, version 3 only](LICENSE), except where a separate license is identified below. The [original MIT notice](licenses/Orka-MIT.txt) applies to code previously released under MIT. Third-party dependencies and assets retain their own licenses and trademarks.

## Included visual assets

- **Inter Variable:** the font distributed by `@fontsource-variable/inter`, including the font embedded in the generated component gallery, is under the SIL Open Font License 1.1. Its notice is preserved in [licenses/Inter-OFL.txt](licenses/Inter-OFL.txt).
- **IBM Plex Mono:** the font distributed by `@fontsource/ibm-plex-mono`, used for skill source files and comparisons, is under the SIL Open Font License 1.1. Its notice is preserved in [licenses/IBM-Plex-Mono-OFL.txt](licenses/IBM-Plex-Mono-OFL.txt).
- **Primer Octicons:** copied icon artwork in `apps/mac/public/onboarding` and the historical design specimens in `docs/design-system` remains under the MIT license. Its notice is preserved in [licenses/Octicons-MIT.txt](licenses/Octicons-MIT.txt).
- **Lucide:** the icons rendered through `lucide-react` are ISC licensed, with portions derived from Feather under the MIT license. The supplied notice is preserved in [licenses/Lucide-ISC.txt](licenses/Lucide-ISC.txt). The GitHub mark in `apps/mac/src/components/ui/icons.tsx` identifies GitHub; that mark belongs to its owner and is not licensed as Orka artwork.
- **Provider marks:** the SVGs in `apps/mac/public/source-icons` identify Codex and Claude. Those product names and marks belong to their respective owners and are not licensed as Orka artwork. Distribution rights and brand-guideline compliance must be checked before a public release; retaining these files is not an assertion of ownership or endorsement.
- **Orka app artwork:** the supplied app-icon PNGs and their derived favicon/ICNS are project assets. Maintainers must confirm permission to distribute them under the project license before publication.

## Dependencies

- **Agentation:** development and explicit internal annotation builds use `agentation` under PolyForm Shield 1.0.0. Its upstream terms are linked from the [package](https://www.npmjs.com/package/agentation/v/3.1.2). Ordinary production builds omit it.
- **Fluid Functionalism:** the adapted hover hook, highlight component, and spring definitions are from the [Fluid Functionalism registry](https://github.com/mickadesign/fluid-functionalism/tree/1f716642a455c7a66e4cc7087c917dbe109f7943/registry/default). The upstream MIT notice is preserved in [licenses/Fluid-Functionalism-MIT.txt](licenses/Fluid-Functionalism-MIT.txt).
- **Skullet:** measured skeleton loading states are MIT licensed. Its notice is preserved in [licenses/Skullet-MIT.txt](licenses/Skullet-MIT.txt).

JavaScript dependencies are locked in `bun.lock`; Rust dependencies are locked in `apps/mac/src-tauri/Cargo.lock` and, for the thencee CLI, `cli/Cargo.lock`. Third-party dependencies are not vendored into the source repository. The first-party client protocol package is included under MIT with its provenance and checksums in `vendor/manifest.json`. The [dependency license inventory](docs/dependency-licenses.md) records declared licenses and upstream locations for the locked packages. Metadata is an inventory, not a substitute for a dependency's actual license terms.

The dependency graph includes permissive licenses, the SIL Open Font License, Unicode and data licenses, and MPL-2.0 components. Preserve upstream notices and review applicable source-distribution obligations when distributing compiled binaries or modified dependency code. The included server has its own [notices](server/THIRD_PARTY_NOTICES.md) and [locked npm inventory](server/docs/dependency-licenses.md); Node/Debian, PostgreSQL, GoTrue and Caddy container images retain their upstream licenses and notices.

Before a binary release, refresh the inventory, collect the notices and corresponding-source information for the dependencies actually shipped, and include them with the distributable. Source release and binary release have separate checklists in [docs/release-checklist.md](docs/release-checklist.md).
