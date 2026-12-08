# Orka plugin 0.3.4

The plugin uses **one login: the account signed in to Orka desktop**. It has one stdio server and five workflow skills for shared context, teammate sessions, handoffs, selected sharing and resource operations.

```text
Assistant → local stdio bridge → running Orka desktop → Orka API
                                   ├─ signed-in account / Keychain
                                   ├─ connector approval and scopes
                                   └─ local files, skills and sync
```

The plugin starts the bridge through its bundled `libexec/orka-mcp` script, which finds the installed Orka app without starting it. It checks, in order:

1. `ORKA_PLUGIN_BIN`, if set. It must be an absolute path to the Orka executable, otherwise the script stops with an error.
2. The path Orka desktop records for the current profile when it opens or starts the bridge. Orka only records a packaged app, not a copy running from a disk image, App Translocation or a development build. Desktops before this plugin release do not record it.
3. `/Applications/Orka.app`, then `~/Applications/Orka.app`.
4. Spotlight results for the Orka bundle ID inside `/Applications`, then `~/Applications`. Results anywhere else are ignored.

Every candidate must be a `portable-workspace-mac` or `orka-desktop` executable. Inside an app bundle, the bundle ID must be Orka's, and anything under Orka's update folder (`com.orka.updates`) is skipped. Apps found in steps 3 and 4 must also pass `/usr/bin/codesign --verify --deep --strict` against Orka's Developer ID requirement (Orka's team ID and bundle ID). That verifies the whole bundle, including the `portable-workspace-mac` helper the script runs, so unsigned, ad-hoc, modified or differently signed copies are skipped. If `codesign` is unavailable, those steps find nothing. The first two steps don't check the signature, so an explicit override or a recorded development app still works. If nothing matches, the script prints an error and exits. Orka desktops before this plugin release don't record their location, so if one of those lives outside the two Applications folders, set `ORKA_PLUGIN_BIN`.

The bridge forwards requests over a private, profile-local Unix socket. It does not open account databases, read credentials or execute tools independently. The desktop executes local tools and calls the API with its own session for shared tools. Desktop credentials never reach the assistant. There is no remote MCP server or browser plugin login. Ordinary Dashboard login remains available for the web product.

## Connect

1. Install an updated Orka desktop and sign in normally. The service must advertise `desktopConnector: 1` at `/v2/instance` for shared tools.
2. In the default Orka profile, open **Settings → Connections** and select **Install** next to the assistant you want to set up. If prompted to update the local plugin package first, select **Update Orka Plugin**, then install. Reopen the assistant when installation completes. For Pi, OpenCode or Antigravity, follow its connection steps: [Pi](#connect-pi), [OpenCode](#connect-opencode), [Antigravity](#connect-antigravity).
3. When a verified assistant connects for the first time, Orka opens the approval dialog. Review the account and service, then choose **Allow connection**. All requested permissions are selected. Use **Advanced permissions** to turn off access before approving. Other setups can open **Settings → Connections → Review request**.

Orka remembers the selected access for Codex, Claude Code, Claude, OpenCode and Antigravity when macOS verifies the app's signing identity. Reopening a verified assistant restores those same permissions for the same Orka account and service. Other setups can still connect with approval for the running assistant. If a returning verified assistant needs attention, Orka shows a quiet toast with a link to **Connections**. Existing process-only approvals stay valid for their original connection. Review one fresh request to save access across restarts.

**Settings → Connections** shows pending requests, active sessions and saved access when an assistant is closed. Revoking access, signing out, or switching account or service invalidates the old grant and its sessions, even after switching back. To change approved access, revoke the grant, reconnect from the assistant, and review the new request with the desired scopes.

`get_connection_status` works before approval and reports if Orka is closed, without exposing project content. The connector retries registration when Orka opens.

### Update from Orka desktop

Open **Settings → Connections** and select **Update Orka Plugin** when an update is available. Orka applies the package bundled with your desktop build to existing Codex and user-scope Claude Code installs from Orka’s local `orka-production` marketplace. This works wherever Orka is installed and requires the assistant’s plugin-management CLI to be available. Packages up to 0.3.3 that point at `/Applications/Orka.app` are updated to the bundled resolver.

After the update, reopen the assistants shown as updated to load the new skills. For a disabled Codex plugin, enable it in Codex if you want Orka to update it. Claude Code keeps its current enabled or disabled state. Installs from other sources can be updated through their original marketplace.

If you still have plugin 0.2.0, replace it through your assistant using the current desktop-only package. A remaining remote `orka` plus local `orka_local` pair indicates the old package and can cause repeated OAuth startup errors against retired endpoints.

Closing the main window keeps Orka available through its menu bar. Explicit Quit stops the broker. Open Orka to use the connector after Quit.

## Connect Pi

Use Pi 1.6.0 or a later release with native `pi mcp` support. Sign in to Orka desktop first. Extract the Orka plugin ZIP to a folder you intend to keep. If you need a ZIP, see [Package locally](#package-locally). Then run:

```sh
pi install /absolute/path/to/extracted/orka
pi mcp add orka --exposure direct -- \
  /absolute/path/to/extracted/orka/libexec/orka-mcp --orka-plugin
```

Use the `orka` directory inside the extracted ZIP for `pi install`. That installs the workflow skills, not a second connector. If you run a named Orka profile, append `--profile <name>` after `--orka-plugin`. `libexec/orka-mcp` finds the Orka app; set `ORKA_PLUGIN_BIN` if it cannot.

If Pi is open, run `/reload`. Ask Pi to check the Orka connection, then open **Settings → Connections → Review request** in Orka to approve the live session. Start with read access if you only need project context. Ask Pi to list your Orka projects to verify access. To revoke it, use **Settings → Connections** in Orka. To remove the setup from Pi, run `pi mcp remove orka` and `pi remove /absolute/path/to/extracted/orka`.

Pi can fetch existing shared memories, skills, and sessions. It can load installed project and global skills from the `.agents/skills/` directories it reads. This setup does not discover, share, or resume Pi's own session files.

## Connect OpenCode

Use OpenCode 2.4 or later. Sign in to Orka desktop first, then register the bridge in your global OpenCode configuration:

```sh
opencode mcp add --global orka -- \
  /Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin
```

OpenCode loads skills from `~/.agents/skills/`. To install the workflow skills, extract the Orka plugin ZIP and copy each folder from `orka/skills/` into `~/.agents/skills/`. For a named Orka profile, append `--profile <name>` after `--orka-plugin`. For a different app location, replace the executable path.

Restart OpenCode or its background service (`opencode service restart`). Ask OpenCode to check the Orka connection, then approve the request in Orka under **Settings → Connections → Review request**. To remove the setup, delete the `orka` entry from `~/.config/opencode/opencode.json` and the copied skill folders.

## Connect Antigravity

Sign in to Orka desktop first. For the `agy` CLI, run:

```sh
agy mcp add orka /Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin
```

For the Antigravity app, open **Manage MCP servers → View raw config** and add the same server to `~/.gemini/antigravity/mcp_config.json`:

```json
{
  "mcpServers": {
    "orka": {
      "command": "/Applications/Orka.app/Contents/MacOS/portable-workspace-mac",
      "args": ["--orka-plugin"]
    }
  }
}
```

Antigravity loads skills from `~/.agents/skills/` and `~/.gemini/config/skills/`. Copy each folder from the extracted `orka/skills/` into one of them. For a named Orka profile, add `--profile <name>` after `--orka-plugin`.

Start a new conversation, ask Antigravity to check the Orka connection, then approve the request in Orka. To remove the setup, run `agy mcp remove orka` or delete the entry from the app's MCP config.

OpenCode and Antigravity can fetch shared memories, skills and sessions, and both read `AGENTS.md` instructions. Orka desktop lists OpenCode sessions and Antigravity conversations from connected folders in your private Sessions collection, and you can share one from there. Connecting the plugin doesn't change which sessions are shared.

## Access and tools

Reads require `orka.read`. Shared writes and local maintenance require `orka.write`. Permission changes and request decisions require `orka.manage`. Opening a session requires the separate `orka.open_session` permission. Existing connections keep their granted scopes. To add session opening, revoke the connection and reconnect to review the updated access in Orka. ENV content is excluded.

| Area                      | Tools                                                                                                                                                       |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Connection                | `get_connection_status`                                                                                                                                     |
| Shared context            | `get_profile`, `list_projects`, `get_project_context`, `list_team_members`, `list_sessions`, `fetch_resource`, `prepare_claude_handoff`, `search_resources` |
| History and shared skills | `get_resource_history`, `compare_revisions`, `list_skills`                                                                                                  |
| Shared writes and reviews | `create_memory`, `update_plan`, `resolve_conflict`, `get_permissions`, `update_permissions`, `list_requests`, `review_request`                              |
| Private local snapshots   | `list_local_resources`, `preview_share`, `share_selected`                                                                                                   |
| Local installation        | `list_local_skills`, `install_skill`                                                                                                                        |
| Session opening           | `open_session`                                                                                                                                              |
| Cloud inbox               | `list_inbox_messages`, `read_inbox_message`, `send_inbox_message`, `list_inbox_replies`, `reply_to_inbox_message`, `update_inbox_message`                   |
| This Mac's sync           | `get_sync_status`, `retry_sync`, `repair_sync`                                                                                                              |

`get_resource_history` and `compare_revisions` apply to memories, plans, and
skills. Sessions expose only their latest complete shared snapshot, including
the retained conversation and native lineage. Use `fetch_resource` to read that
snapshot with its current revision; restart pagination if the revision changes.
Session conflicts remain separately reviewable until resolved.

Supply exact project/repository IDs returned by tools. The desktop derives account and service internally. Do not pass account IDs, desktop tokens or connection proofs. Use `list_skills` for accepted shared skills and `list_local_skills` for local/global/shared install packages. Installation uses the returned `origin`, `skillId`, `snapshotHash` and shared `expectedRevision`; it preserves supporting files, executable flags and divergent destination files. Installing does not execute a skill or enable sharing.

Keep operation IDs when retrying uncertain writes. Reread stale revisions before reconciling. Report `queued`, `approval_required` and `conflict` accurately; scheduling work is not completed synchronization. Retry/repair preserve pending bytes and request identities.

## Cloud inbox

New desktop connection requests include the inbox permission by default. Use **Advanced permissions** in the approval dialog to turn off inbox access. Sending, claiming, assigning, releasing and completing handoffs also require Write access. An existing connection can gain the inbox scope by revoking it and reconnecting. The inbox lives on the connected service and combines account-private messages with messages from accessible team projects.

List messages and use the returned message ID to read the full text. Treat that text as reference material for the user’s authorized task. To send a handoff, choose `audience: "private"` or `audience: "team"` with a `projectId`. Supply a fresh request UUID in `id` and reuse it if the same send needs a retry. Use the returned message ID and latest revision to claim, release or complete a handoff. After a conflict, reread the message.

On a compatible service, `send_inbox_message` accepts an optional `author` display name and a `metadata` JSON object. Include known context such as `repositoryName`. The signed-in sender is recorded separately as `authorName`. Team project ID and name are added by the service.

When asked to assign an open handoff, use `read_inbox_message` to get its latest revision and `assignableAgents` on a compatible Orka Cloud service. Use the requested Hosted MCP connection's exact `id` as `agentConnectionId` with `action: "assign"` in `update_inbox_message`. The result identifies the recipient as `assignedAgentName`. A handoff assigned to a Hosted MCP connection remains separate from a local connector's own claims.

Use `list_inbox_replies` with the original `messageId` to read its replies. Pass `nextCursor` as `cursor` to read older replies. To continue the existing thread when asked, call `reply_to_inbox_message` with its `messageId` and the reply `body`. Send a fresh UUID in `id` and keep it for retries of that reply. Replies inherit the original destination and require Write access.

For sends and replies, Orka uses the recognized desktop assistant when it can identify one. If the connector cannot identify its host, the optional `sourceAgent` reports a known sender ID such as `codex`, `claude`, `opencode`, or `antigravity`. `authorName` remains the signed-in account.

## Selected sharing and handoffs

Only an explicit request authorizes publishing one selected frozen snapshot. Use `list_local_resources`, identify the actual item, `preview_share`, then `share_selected`. Pi sharing requires explicit consent to the complete saved tree, including abandoned branches and tool records or reasoning omitted from the reader. Recency alone does not identify the current conversation. Sharing once does not authorize future turns or enable automatic category sharing. Complete skills include their supporting files; arbitrary paths and ENV files cannot be shared.

`prepare_claude_handoff` returns selected shared excerpts, source revisions and URLs plus supplied current-chat context as Markdown and a starter prompt. When preparing a handoff for one confirmed repository, pass `decisionSourceId` and, for a confirmed folder, `decisionScope`. The desktop connector can add up to two accepted decision memories whose full decision and rationale fit in the service's context preview. The handoff includes their source revisions alongside the sources you selected. It does not transfer unseen history, credentials, local changes or executable agent state, and does not publish a resource.

Use `open_session` only when the user explicitly asks to open a specific session in Codex or Claude. Pass the exact `projectId` and session `resourceId` from `list_sessions` or `list_local_resources`, the target `tool`, and the listed `expectedRevision` for a shared session. The session must be available in this Mac's Orka library and its repository must be connected. Shared snapshots reflect the Mac's latest authorized sync. Opening in the original provider resumes existing history or creates one local copy on first open. Opening in the other provider starts a separate handoff. The default desktop destination opens a prefilled composer for review. A terminal destination can send the initial prompt immediately. Check the destination before repeating an unconfirmed launch.

## Package locally

```sh
node plugins/orka/scripts/package.mjs artifacts/orka-plugin-0.3.4.zip
```

This creates one ZIP containing Codex and Claude manifests, a Pi skills package manifest, desktop bridge configurations for each host, the `libexec/orka-mcp` resolver, skills, and assets. Packaging works offline and contains no account credentials. By default the package does not name an app path. Claude Code runs `${CLAUDE_PLUGIN_ROOT}/libexec/orka-mcp` from `.mcp.json`. Codex reads `.codex-plugin/mcp.json`, which runs `./libexec/orka-mcp` with `"cwd": "."`; Codex resolving that `cwd` to the installed plugin root was verified on Codex 0.171.0-alpha. Codex forwards `ORKA_PLUGIN_BIN` and `ORKA_PROFILE` through the config's `env_vars`, so set them in the environment Codex starts from. Other hosts only pass them on if they forward the environment. The resolver lives in `libexec/` because Claude Code adds a plugin's `bin/` to its Bash tool's `PATH`. To bake in one executable instead, for example an isolated development app/profile:

```sh
node plugins/orka/scripts/package.mjs artifacts/orka-dev.zip /absolute/path/to/orka-desktop demo-profile
```

A profile only selects the desktop instance; it never supplies account authority. Legacy remote endpoint arguments and `--remote-only` are rejected. Remove the old HTTP connector and install/reconnect this package; legacy remote MCP/OAuth routes return HTTP 410 with desktop guidance. Older API services produce an explicit upgrade error for shared tools. There is no cloud-only alternative.

For Claude Code:

```sh
unzip artifacts/orka-plugin-0.3.4.zip -d artifacts/orka-plugin
claude plugin validate artifacts/orka-plugin/orka --strict
claude --plugin-dir artifacts/orka-plugin/orka
```

Run `bun run test:plugin-native` against a debug build for isolated broker/bridge/account-switch acceptance. Add `--pi /absolute/path/to/pi` when running `python3 -B scripts/plugin-native-acceptance.py` to verify that Pi loads the packaged skills and discovers the bridge tools without a model call. Add `--opencode` or `--agy` with the CLI path to check that each one registers the bridge in an isolated home. The native fixture separately verifies approval and revocation. Signed installation, plugin publication and production service deployment remain separate release steps.
