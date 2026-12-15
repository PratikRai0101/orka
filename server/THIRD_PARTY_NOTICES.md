# Third-party notices

Orka API source is licensed under the [GNU General Public License, version 3 only](LICENSE), except where a separate license is identified. The [original MIT notice](licenses/Orka-MIT.txt) applies to source previously released under MIT. Dependencies and container base images retain their own licenses.

## Included visual assets

The Hosted MCP consent page embeds the images in `internal/server/templates/hosted-mcp-consent-assets`.

- **Assistant marks:** `claude.png`, `cursor.svg` and `grok.jpg` identify Claude, Cursor and Grok when one of them asks to connect. Those names and marks belong to their respective owners, are shown only to identify those assistants and are not licensed as Orka artwork. Including them is not an assertion of ownership or endorsement.
- **Orka artwork:** `orka.png`, `plug.png`, `wave-dark.png` and `wave-light.png` are project assets. Maintainers must confirm permission to distribute them under the project license before publication.

## Dependencies

The [dependency inventory](docs/dependency-licenses.md) records the locked npm graph, including development tools. Runtime npm packages retain their upstream license files in the images. Node/Debian, PostgreSQL, GoTrue, Caddy and the test-only Mailpit image have separate upstream notices and distribution terms. Preserve notices when redistributing or modifying them.

The separately distributed [protocol package](packages/protocol/LICENSE) is licensed under MIT. Desktop fonts, icons, artwork and Rust dependencies are owned and documented in the [Orka client repository](https://github.com/whysosaket/orka); they are not part of these server images.
