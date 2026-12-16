# Orka plugin 0.3.6

The plugin gives an assistant Orka's tools and five workflow skills for shared context, teammate sessions, handoffs, selected sharing and operations. Orka desktop installs it and chooses how the assistant connects:

- **Hosted MCP.** The assistant connects to the service itself, and you sign in from the assistant. Codex and Claude Code connect this way when the service offers Hosted MCP for them, as Orka Cloud does, and so do OpenCode, Pi and Antigravity when the service offers it for that assistant.
- **Local connector.** The assistant connects through the running Orka desktop and uses the account signed in there. Any assistant that the service doesn't offer Hosted MCP for connects this way.

The skills work with either. Hosted MCP can't act on files on this Mac, so for those actions the skills point to thencee or the Orka app. [Access and tools](#access-and-tools) lists where each one is.

## Connect

1. Install an updated Orka desktop and sign in. For Hosted MCP, Orka desktop writes the URL the service advertises at `/v2/instance` into the plugin. The local connector needs `desktopConnector: 1` for shared tools.
2. In the default Orka profile, open **Settings → Connections** and select **Install** next to the assistant you want to set up. If prompted to update the local plugin package first, select **Update plugin**, then install. Reopen the assistant when installation completes. OpenCode, Pi and Antigravity have their own steps in [Connect OpenCode](#connect-opencode), [Connect Pi](#connect-pi) and [Connect Antigravity](#connect-antigravity).
3. With Hosted MCP, sign in from the assistant. It opens a browser where you sign in to Orka, choose the projects and data it can use, and approve. In Claude Code, run `/mcp` if it asks you to sign in. With the local connector, review the account, service and requested permissions in Orka and choose **Allow connection**. A local connection without a verified assistant can open **Settings → Connections → Review request**.

### Hosted MCP

Each assistant keeps its own Hosted MCP sign-in, separate from Orka desktop's, so it works while Orka desktop is closed. A connection lasts 30 days, then the assistant asks you to sign in again. To give it another project, use **Choose projects** under **Account → Cloud connections** in the Orka Dashboard, or on a self-hosted service's `/hosted-mcp/connections` page. Revoke it in the same place. In Orka desktop, **Settings → Connections** shows which assistants use Hosted MCP and how each one signs in, and lists the account's hosted connections with their last use and expiry. **Manage** opens the page above.

When you sign out of Orka desktop, sign in as another account, or switch to another service, Orka signs each assistant that it connected through Hosted MCP out of Orka, so that its next Orka call asks you to sign in and the approval shows the account you use now. It runs the assistant's own command: `codex mcp logout orka`, `claude mcp logout plugin:orka:orka`, `opencode mcp logout orka` or `pi mcp logout orka`. A new service, chosen in Settings or on the sign-in screen, also moves each assistant whose connector it changes, as **Update plugin** does, and that assistant signs out before and after the move, so that neither service keeps its sign-in. If the sign-out before the move fails, the sign-in to the service it left stays until the assistant moves back to that service, which signs it out. Antigravity has no such command, so **Settings → Connections** asks you to sign out of Orka there from **MCP Servers → Sign Out**, and names the command for any other assistant whose sign-out failed. Select **Done** once you have. Orka doesn't sign out an assistant in which you turned Orka off, so sign it out yourself when you turn Orka back on there. An assistant that is running may keep its sign-in until you reopen it. This happens in the default Orka profile only, where Orka sets up the assistants. Signing in again as the same account after your session ends signs nothing out.

The thencee commands that the skills suggest need thencee signed in to the same account. With Hosted MCP, `create_cli_login` returns a single-use sign-in command when the service and the connection allow it.

### Local connector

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

The bridge forwards requests over a private, profile-local Unix socket. The desktop executes local tools and calls the API with its own session for shared tools. Desktop credentials stay in Orka.

When the service offers Hosted MCP, a Codex or Claude Code local connector left from an earlier install stops with a message to update the plugin in **Settings → Connections**. OpenCode's and Antigravity's stop only once Orka has moved that assistant to the service's Hosted MCP, and only while its `orka` server is still that one, so a setup Orka hasn't updated keeps working. For Antigravity, that is the plugin's connector, which Antigravity names `orka_orka`, and the message says to reopen Antigravity and sign in to it. The local connector checks the service before running a tool, so the service must be reachable. Running the update again retries a failed switch as well as installing a new version. Orka can't verify Pi by its signature, so Pi's local connector never stops, and **Update plugin** replaces the one Orka added.

Orka remembers the selected access for Codex, Claude Code, Claude, OpenCode and Antigravity when macOS verifies the app's signing identity. Reopening a verified assistant restores those same permissions for the same Orka account and service. Other setups can still connect with approval for the running assistant. If a returning verified assistant needs attention, Orka shows a quiet toast with a link to **Connections**. Existing process-only approvals stay valid for their original connection. Review one fresh request to save access across restarts.

**Settings → Connections** shows pending requests, active sessions and saved access when an assistant is closed. Revoking access, signing out, or switching account or service invalidates the old grant and its sessions, even after switching back. To change approved access, revoke the grant, reconnect from the assistant, and review the new request with the desired scopes.

The local connector's `get_connection_status` works before approval and reports if Orka is closed or busy, without exposing project content. Background project syncs don't delay registration. Registration waits a few seconds for an account-wide sync, a retry of a single project, an account change or another operation on the whole workspace. While Orka is closed or still busy, the status is `unavailable` or `busy` and has no `connection`. The connector keeps retrying and connects on a later call, without restarting the assistant.

Tools that the Orka service answers, and `get_sync_status`, don't wait for syncs. `share_selected`, and listing, previewing and installing a project's skills, run beside other projects' syncs. While that project syncs, or Orka works on the whole workspace, they wait up to a few seconds, then report that Orka is busy. Listing or previewing memories, sessions and plans, a consumer's preview or share, installing a skill into an assistant's own skills folder, `retry_sync` and `repair_sync` need the whole workspace, so any sync makes them wait the same way.

### Update from Orka desktop

Open **Settings → Connections** and select **Update plugin** when an update is available. Orka applies the package bundled with your desktop build to existing Codex and user-scope Claude Code installs from Orka’s local `orka-production` marketplace, and to the OpenCode, Pi and Antigravity setups it installed. This works wherever Orka is installed and requires the assistant’s plugin-management CLI to be available. Packages up to 0.3.3 that point at `/Applications/Orka.app` are updated to the bundled resolver.

After the update, reopen the assistants shown as updated to load the new skills. For Pi, restart it or run `/reload`. If the update moved an assistant between Hosted MCP and the local connector, Settings says what to do next: sign in once from the assistant, or approve its request in Orka. While Orka runs from a disk image, a switch can wait until you move Orka to Applications, and the assistant's row says so. For a disabled Codex plugin, enable it in Codex if you want Orka to update it. Claude Code keeps its current enabled or disabled state. Installs from other sources can be updated through their original marketplace.

If you still have plugin 0.2.0, replace it from Orka Settings. A remaining remote `orka` plus local `orka_local` pair indicates the old package and can cause repeated OAuth startup errors against retired endpoints.

Closing the main window keeps Orka available through its menu bar. Explicit Quit stops the broker. Open Orka to use the local connector after Quit.

## Connect Pi

Pi connects through Hosted MCP when the service offers it for Pi, and through the local connector otherwise. Use Pi 1.6.0 or later. Sign in to Orka desktop first. In the default Orka profile, open **Settings → Connections** and select **Install** next to Pi. That one action:

- writes Orka's context extension to `extensions/orka/index.ts` in Pi's agent folder (`PI_CODING_AGENT_DIR`, or `~/.pi/agent`), with an `orka-hook.json` file beside it that names the Orka app and profile;
- registers the `orka` server by running Pi's own `pi mcp add orka --exposure direct`, with `--url` and the service's Hosted MCP URL, or with the local connector's command. `pi mcp add` replaces the whole entry, so Orka replaces an `orka` server only when it is Orka's and no longer fits: one that runs the Orka app for your profile, even one you added by hand or one from before you moved the app, once the service offers Hosted MCP for Pi or the app moves, or the remote server Orka added, after the service's Hosted MCP moves or stops accepting Pi. A remote `orka` server already at the service's Hosted MCP URL counts as Orka's. An `orka` server you turned off stays as it is, and so does any other;
- copies the workflow skills into `skills/` in the same folder.

If another server in Pi's `mcp.json` already connects to the service's Hosted MCP, such as one you added under another name, **Install** and **Update plugin** name it and change nothing. Remove that server from Pi's configuration, then try again.

Without a record of its setup, such as before the first **Install** or after **Remove**, Orka can't tell a remote `orka` server you added from one it added for another service. **Install** then stops at a remote `orka` server other than the service's Hosted MCP for Pi and changes nothing, so that Pi isn't left on another service. Remove that server from Pi's configuration, then install again.

Orka never edits Pi's `mcp.json` itself and doesn't use `pi install`. Installing again leaves an unchanged setup alone. Pi loads extensions only when it starts, so restart Pi, or run `/reload` in a session that is already open.

With Hosted MCP, run `pi mcp login orka`. It opens a browser where you sign in to Orka, choose what Pi can use, and approve. `pi mcp list` then shows Orka's tools. With the local connector, ask Pi to check the Orka connection, then approve the live session in Orka under **Settings → Connections → Review request**. Orka can't verify Pi by its signature, so an approval lasts only while that Pi process runs. Start with read access if you only need project context.

Orka uses `PI_CODING_AGENT_DIR` only when Orka itself was started with it. Orka opened from the Finder or the Dock doesn't see variables set in your shell, so it uses `~/.pi/agent`.

The context extension gives Pi the same automatic context as Claude Code and Codex hooks, with either connector. When a session starts and on each prompt, it asks Orka for matching shared memory and adds it to the conversation as a hidden message, which Pi keeps for later turns and resumed sessions. Orka's transcript view doesn't show that message, but it is saved in Pi's session file, so sharing the complete Pi session includes it. Like a Claude Code transcript, a shared Pi session lists the memories Orka delivered into it, so the service shows it only to people who can read those memories. A Pi started from another Pi, such as a subagent, gets none. If Orka is slow or fails, the prompt continues without context after at most three seconds. Pi sends all added context with every request, so Orka adds at most 16,000 bytes to one Pi session, and a resumed session doesn't receive again what it already holds. After that, Pi can still ask Orka's tools for task-specific context.

**Update plugin** also refreshes the Pi setup, including the app path if Orka has moved, and the connector when the service starts or stops offering Hosted MCP for Pi or moves its Hosted MCP address. A skill folder that differs from Orka's copy, because you edited it or copied it there yourself, is left as it is, and Orka lists what it kept. **Remove** deletes the files Orka wrote, except any you have changed since, and lists what it left. It runs `pi mcp remove orka` first while the `orka` entry is Orka's, turned on or off: one that runs Orka for your profile, including from an earlier location, or Orka's remote server. If a file then can't be removed, **Update plugin** adds the connector back. An entry that runs anything else, Orka for another profile, or a remote server you pointed at another URL, stays. If you delete the entry yourself, Orka leaves it deleted: Pi still shows as up to date and **Install** isn't offered. To add it back, select **Remove**, then **Install**. Restart Pi or run `/reload` after an update or removal.

`skills/` and `extensions/` can be links to folders you own, as dotfile setups often make them, but not into a folder another assistant reads, such as `~/.agents/skills`, OpenCode's configuration folder, `~/.gemini`, `~/.claude` or `~/.codex`, where Orka's Pi skills would load in that assistant too. Orka doesn't follow any other link in its folders. If one is in the way, **Install** and **Remove** say which one to move away. **Remove** still deletes the files it can reach and the connector, and keeps its record of the rest, so you can select **Remove** again after you move that link.

If you followed earlier instructions that ran `pi install` on the extracted Orka plugin, run `pi remove /absolute/path/to/extracted/orka` after installing, so Pi doesn't load two copies of the skills. The `orka` connector you added then keeps working. If it runs the Orka app, Orka treats it as its own, so on a service that offers Hosted MCP for Pi, **Install** replaces it with the remote server. Otherwise Orka leaves it as it is.

**Install** is the supported way to add the skills and automatic context. If you can't use it, for example with a named Orka profile, you can register just the bridge by hand:

```sh
pi mcp add orka --exposure direct -- \
  /Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin
```

For a named Orka profile, append `--profile <name>` after `--orka-plugin`. On a service that offers Hosted MCP for Pi, add the remote server instead: run `pi mcp add orka --url` with the `hostedMcpServer.url` from the service's `/v2/instance` and `--exposure direct`, then `pi mcp login orka`. Pi then has Orka's tools, but not the workflow skills or automatic context. To remove it, run `pi mcp remove orka`.

Pi can fetch existing shared memories, skills, and sessions. Orka lists Pi's own sessions whether or not this setup is installed; see [Pi session discovery and sharing](../../docs/session-compatibility.md#pi-session-discovery-and-sharing).

## Connect OpenCode

OpenCode connects through Hosted MCP when the service offers it for OpenCode, and through the local connector otherwise. Use OpenCode 2.4 or later, either the `opencode` CLI or the OpenCode desktop app. Sign in to Orka desktop first. In the default Orka profile, open **Settings → Connections** and select **Install** next to OpenCode. That one action:

- writes Orka's context plugin to `plugins/orka/index.ts` in OpenCode's global configuration folder (`$XDG_CONFIG_HOME/opencode`, or `~/.config/opencode`), with an `orka-hook.json` file beside it that names the Orka app and profile;
- registers the `orka` server by running the OpenCode CLI's own `mcp add --global orka`, with `--url` and the service's Hosted MCP URL, or with the local connector's command. Orka replaces an `orka` server only when it is Orka's and no longer fits: its local connector once the service offers Hosted MCP for OpenCode, one that runs Orka from an earlier location, such as before you moved the app, or the remote server Orka added, after the service's Hosted MCP moves or stops accepting OpenCode. A remote `orka` server already at the service's Hosted MCP URL counts as Orka's. An `orka` server you turned off stays as it is, and so does any other;
- copies the workflow skills into `skills/` in the same folder, where only OpenCode loads them.

If another server in OpenCode's global configuration already connects to the service's Hosted MCP, such as one you added under another name, **Install** names it and changes nothing. Remove that server from OpenCode's configuration, then install again.

Without a record of its setup, such as before the first **Install** or after **Remove**, Orka can't tell a remote `orka` server you added from one it added for another service. **Install** then stops at a remote `orka` server other than the service's Hosted MCP for OpenCode and changes nothing, so that OpenCode isn't left on another service. Remove that server from OpenCode's configuration, then install again.

Orka never edits OpenCode's configuration files itself and never reads OpenCode's database. Installing again leaves an unchanged setup alone. If only the OpenCode desktop app is installed, Orka uses the CLI inside it. Reopen OpenCode. If it doesn't show the `orka` server, restart its background service with `opencode service restart`, or with the app's CLI (`/Applications/OpenCode.app/Contents/Resources/opencode-cli`) if you use the app, which can leave that service running after you quit it.

With Hosted MCP, run `opencode mcp auth orka`. It opens a browser where you sign in to Orka, choose what OpenCode can use, and approve. `opencode mcp list` then shows `orka` as connected. With the local connector, ask OpenCode to check the Orka connection, then approve the request in Orka under **Settings → Connections → Review request**. Orka recognizes the app and the standalone CLI as OpenCode, so access you approve is remembered for either.

The context plugin gives OpenCode the same automatic context as Claude Code and Codex hooks, with either connector. On each prompt it asks Orka for matching shared memory and adds it to that message, so later turns and restarts keep it. Subagent sessions are skipped. If Orka is slow or fails, the prompt continues without context after at most three seconds. OpenCode keeps all added context for the life of a session, so Orka adds at most 16,000 bytes to one OpenCode session. After that, OpenCode can still ask the bridge for task-specific context.

**Update plugin** also refreshes the OpenCode setup, including the app path if Orka has moved, and the connector when the service starts or stops offering Hosted MCP for OpenCode. A skill folder that differs from Orka's copy, because you edited it or copied it there yourself, is left as it is, and Orka lists what it kept. **Remove** deletes the files Orka wrote, except any you have changed since, and lists what it left. OpenCode has no command that removes an MCP server, so the `orka` entry stays in your OpenCode configuration until you delete it there. If you delete it yourself, Orka leaves it deleted: OpenCode still shows as up to date and **Install** isn't offered. To add it back, select **Remove**, then **Install**.

`skills/` and `plugins/` can be links to folders you own, as dotfile setups often make them, but not into a folder another assistant reads, such as `~/.agents/skills`, Pi's agent folder, `~/.gemini`, `~/.claude` or `~/.codex`, where Orka's OpenCode skills would load in that assistant too. Orka doesn't follow any other link in its folders. If one is in the way, **Install** and **Remove** say which one to move away. **Remove** still deletes the files it can reach and keeps its record of the rest, so you can select **Remove** again after you move that link.

If you followed earlier instructions that copied Orka's skills into `~/.agents/skills/`, delete those `orka-*` folders after installing. Codex reads that folder too, and OpenCode would otherwise load both copies.

**Install** is the supported way to add the skills and automatic context, because Orka keeps track of the files it writes under its own names. If you can't use it, for example with a named Orka profile, you can register just the bridge by hand:

```sh
opencode mcp add --global orka -- \
  /Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin
```

If you installed only the OpenCode desktop app, there is no `opencode` command on your `PATH`, so use `/Applications/OpenCode.app/Contents/Resources/opencode-cli` in its place. For a named Orka profile, append `--profile <name>` after `--orka-plugin`. On a service that offers Hosted MCP for OpenCode, you can instead run `opencode mcp add --global orka --url` with the `hostedMcpServer.url` from the service's `/v2/instance`, then `opencode mcp auth orka`. OpenCode then has Orka's tools, but not the workflow skills or automatic context. Don't copy Orka's skill or plugin files into OpenCode's configuration folder yourself. **Install** keeps a skill folder you copied instead of updating it, and stops if it finds a plugin file Orka didn't write. To remove a manual setup, delete the `orka` entry in `~/.config/opencode/opencode.json`.

## Connect Antigravity

Antigravity connects through Hosted MCP when the service offers it for Antigravity, and through the local connector otherwise. Sign in to Orka desktop first. In the default Orka profile, open **Settings → Connections** and select **Install** next to Antigravity. Orka lists Antigravity once the `agy` CLI or the Antigravity app is installed, or once Antigravity has created its own folders in `~/.gemini`. That one action writes one global plugin, `~/.gemini/config/plugins/orka/`, the folder the Antigravity app, IDE and CLI load plugins from:

- `hooks.json` runs Orka when a conversation starts, before each model call and when a turn stops;
- `mcp_config.json` adds Orka's connector, which Antigravity names `orka_orka`: the service's Hosted MCP URL as `serverUrl`, or the bridge. If `~/.gemini/config/mcp_config.json` already has a turned-on `orka` server that is that connector, Orka leaves that one in charge and adds no second connector: with Hosted MCP, one at the service's Hosted MCP URL, and with the bridge, one that runs this Orka app for your profile, such as one you added with `agy mcp add`. Any other `orka` server there doesn't count, so the plugin's connector is added;
- `skills/` holds the workflow skills, beside `plugin.json`, its icon, and an `orka-hook.json` file that records what Orka wrote.

With Hosted MCP, a turned-on `orka` server in `~/.gemini/config/mcp_config.json` that runs Orka's local connector for your profile, from this Orka app or one at another location, such as one you added by hand before, would show beside the plugin's. Orka takes it away by running `agy mcp remove orka`. If it can't, because the `agy` CLI isn't installed or the file has comments, which `agy mcp` doesn't read, **Install** and **Update** stop before changing anything and say to remove `orka` from that file. If `agy` runs but fails, or leaves the server, the plugin's files are already in place, so while the server is still there Antigravity lists both, until the next **Update** takes it away or you remove it. If another server there already connects to the service's Hosted MCP, such as one you added under another name, **Install**, and an **Update** that moves Orka's connector, name it and change nothing. Remove that server, then try again. Orka never edits that file itself, or `~/.gemini/config/config.json`, where Antigravity keeps whether a plugin is turned on. Installing again leaves an unchanged setup alone.

With Hosted MCP, reopen Antigravity and sign in to its `orka_orka` server: in the CLI, `/mcp` lists it under Plugins as `[Auth Needed]` until you do, and in the app it is on the Orka plugin's page. Sign in to Orka in your browser, choose what Antigravity can use and approve, then paste the code you are shown into Antigravity. With the local connector, reopen Antigravity, ask it to check the Orka connection, then approve the request in Orka under **Settings → Connections → Review request**.

The hooks give Antigravity the same automatic context as Claude Code and Codex hooks. A new conversation learns how to ask Orka for more, and the first model call of each turn gets the shared memory that matches your prompt, as a system message that Antigravity keeps in the conversation. A conversation Orka hasn't reached before, such as one resumed with `agy --conversation`, which starts no session, first gets what a resumed Claude Code session gets. Later model calls in a turn and subagents get nothing. If Orka is slow or fails, Antigravity stops waiting for it after five seconds and the turn continues without context. Antigravity sends all added context with every request, so Orka adds at most 16,000 bytes to one conversation. After that, Antigravity can still ask Orka's server for task-specific context. Like a Claude Code transcript, a shared Antigravity conversation lists the memories Orka delivered into it, so the service shows it only to people who can read those memories.

**Update plugin** also refreshes the plugin, including the app path if Orka has moved, moves the plugin's connector when the service starts or stops offering Hosted MCP for Antigravity, and adds or takes away the plugin's connector when such an `orka` server leaves or joins `~/.gemini/config/mcp_config.json`. **Install** and **Update** write Orka's own plugin files, `plugin.json`, `hooks.json`, `mcp_config.json` and the icon, exactly as Orka ships them and replace them even if you edited them, because Antigravity needs them that way. Only a skill folder you edited is kept as it is, and Orka lists it. **Remove** deletes the files Orka wrote, except any you have changed since, and lists what it left; the folder goes once it is empty. An `orka` server in `~/.gemini/config/mcp_config.json` stays until you run `agy mcp remove orka` or delete it there.

Antigravity names a plugin after its folder, so **Install** stops if `plugins/orka/` holds another plugin: a `plugin.json` Orka didn't write, or, without one, anything other than the names of Orka's own files, `orka-*` skill folders and Finder's `.DS_Store`. Otherwise **Install** takes the folder over by the same rules as **Update**, so a skill you edited before a **Remove** is kept. If you ran `agy plugin install` on Orka's package, it is already installed as `orka` and **Install** says so: run `agy plugin uninstall orka` first. If you copied Orka's skills into `~/.gemini/config/skills/` or `~/.agents/skills/` by hand, delete those `orka-*` folders after installing, so Antigravity doesn't load two copies. `plugins/` can be a link to a folder you own, but not into a folder another assistant reads, such as `~/.agents/skills`, OpenCode's configuration folder, Pi's agent folder, `~/.claude` or `~/.codex`. Orka doesn't follow any other link in its folder. If one is in the way, **Install** and **Remove** say which one to move away.

This setup was checked with the `agy` 1.5.27 CLI: the plugin, its hooks, skills and connector load, and Orka's context reaches the model. With `agy` 1.5.31, the plugin with its Hosted MCP connector passes `agy plugin validate --strict`, and `agy mcp remove` takes away the global server, but signing in to `orka_orka` wasn't checked. The Antigravity app and the IDE weren't checked. They load plugins from the same folder, but whether they run its hooks the same way, and which of their processes Orka sees, is unverified. Orka doesn't check Antigravity's version. Its hooks need the event details that CLI 1.5.4 added, so an older CLI gets Orka's tools and skills but no automatic context.

**Install** is the supported way to add the skills and automatic context. If you can't use it, for example with a named Orka profile, you can register just the bridge by hand:

```sh
agy mcp add orka /Applications/Orka.app/Contents/MacOS/portable-workspace-mac --orka-plugin
```

For the Antigravity IDE or App, add the same server to its MCP config file. In the IDE, **Manage MCP Servers → View raw config** opens `~/.gemini/config/mcp_config.json`. In the App, **Customizations → Installed → MCP Servers → Copy Config File Path** gives the file's location:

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

For a named Orka profile, add `--profile <name>` after `--orka-plugin`. On a service that offers Hosted MCP for Antigravity, you can instead run `agy mcp add orka` with the `hostedMcpServer.url` from the service's `/v2/instance`, or give that URL as `serverUrl` in the file, then sign in from `/mcp`. Antigravity then has Orka's tools, but not the workflow skills or automatic context. To remove it, run `agy mcp remove orka` or delete the entry.

OpenCode and Antigravity can fetch shared memories, skills and sessions, and both read `AGENTS.md` instructions. Orka desktop lists OpenCode sessions and Antigravity conversations from connected folders in your Sessions collection. Share one from there, or set the project to share sessions automatically. Connecting the plugin doesn't change which sessions are shared.

## Access and tools

With Hosted MCP, you choose the projects, data types and permissions when you approve the connection, and the service checks them on every call. With the local connector, reads require `orka.read`. Shared writes and local maintenance require `orka.write`. Permission changes and request decisions require `orka.manage`. Opening a session requires the separate `orka.open_session` permission. Existing connections keep their granted scopes. To add session opening, revoke the connection and reconnect to review the updated access in Orka. ENV content is excluded either way.

Hosted MCP always lists its read tools and refuses a call outside the connection's access. It lists the write, inbox, browser handoff, feedback, `sync` and `create_cli_login` tools only when the connection allows them. Its reads can include your Only me items, and its `get_sync_status` reports the service's record of your Orka apps and thencee machines, not this Mac's sync queue.

| Area                      | Local connector                                                                                                                                             | Hosted MCP                                                     |
| ------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- | -------------------------------------------------------------- |
| Connection                | `get_connection_status`                                                                                                                                     | None                                                           |
| Shared context            | `get_profile`, `list_projects`, `get_project_context`, `list_team_members`, `list_sessions`, `fetch_resource`, `prepare_claude_handoff`, `search_resources` | The same, plus `read_project_resource` and `get_session_tools` |
| History and shared skills | `get_resource_history`, `compare_revisions`, `list_skills`                                                                                                  | The same, plus `get_skill_file`                                |
| Shared writes             | `create_memory`, `update_plan`                                                                                                                              | The same, plus `update_memory`                                 |
| Reviews and permissions   | `list_requests`, `review_request`, `get_permissions`, `update_permissions`                                                                                  | `list_requests`                                                |
| Orka feedback             | `get-feedback`                                                                                                                                              | The same                                                       |
| Private local snapshots   | `list_local_resources`, `preview_share`, `share_selected`                                                                                                   | None                                                           |
| Local installation        | `list_local_skills`, `install_skill`                                                                                                                        | None                                                           |
| Session opening           | `open_session`                                                                                                                                              | None                                                           |
| Cloud inbox               | `list_inbox_messages`, `read_inbox_message`, `send_inbox_message`, `list_inbox_replies`, `reply_to_inbox_message`, `update_inbox_message`                   | The same                                                       |
| Browser handoffs          | `list_handoffs`, `create_handoff`                                                                                                                           | The same                                                       |
| Sync                      | `get_sync_status`, `retry_sync`, `repair_sync`, `resolve_conflict`                                                                                          | `get_sync_status`, `sync`                                      |
| thencee sign-in           | None                                                                                                                                                        | `create_cli_login`                                             |

With Hosted MCP, the actions that only the local connector offers are in thencee or the Orka app:

| Action                        | With Hosted MCP                                                                                                                                                                                                                                                                                                                             |
| ----------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| Check the connection          | `get_profile` names the account. The assistant's own MCP settings, such as `/mcp` in Claude Code, show the connection.                                                                                                                                                                                                                      |
| Find items on this Mac        | `search_resources` and `list_sessions` can include your Only me items. Everything else is in the Orka app.                                                                                                                                                                                                                                  |
| Share a selected item         | `thencee share <path> --project <project ID>` shares an instruction file, a Claude memory file, a Codex or Claude plan, or a skill folder at once, without a preview. Anything else, including a session, is shared with **Share with team…** on the item in the Orka app.                                                                  |
| Install a shared skill        | `list_skills` and `get_skill_file` read it. Syncing the project installs it, as in the next row.                                                                                                                                                                                                                                            |
| Retry or repair sync          | `sync`, offered to connections with write access, asks your running Orka apps to sync. `thencee sync` starts the app's sync from the terminal when its sign-in can write and covers sessions, skills, memories, plans and Only me items. Otherwise, choose **Sync now** on the project in the Orka app. `get_sync_status` shows the result. |
| Open a session                | `thencee open <session ID> --project <project ID>` prints a Markdown handoff of a Team session, or saves it with `--out <file>`. **Continue or fork in…** on the session in Sessions in the Orka app opens it, or **Start in Antigravity…** for an Antigravity session.                                                                     |
| Change members or permissions | **Settings → Members** and **Settings → Permissions** in the Orka app.                                                                                                                                                                                                                                                                      |
| Approve or reject a request   | **Reviews** in the Orka app.                                                                                                                                                                                                                                                                                                                |
| Resolve a sync conflict       | **Needs you** in the Orka app's sync status.                                                                                                                                                                                                                                                                                                |

`get_resource_history` and `compare_revisions` apply to memories, plans, and
skills. Sessions expose only their latest complete shared snapshot, including
the retained conversation and native lineage. Read that snapshot with
`read_project_resource` on Hosted MCP or `fetch_resource` on the local
connector, at its current revision; restart pagination if the revision changes.
Session conflicts remain separately reviewable until resolved.

Supply exact project/repository IDs returned by tools. Orka derives the account and service from the connection. Do not pass account IDs, desktop tokens or connection proofs. Use `list_skills` for accepted shared skills. With the local connector, use `list_local_skills` for local/global/shared install packages. Installation uses the returned `origin`, `skillId`, `snapshotHash` and shared `expectedRevision`; it preserves supporting files, executable flags and divergent destination files. Installing does not execute a skill or enable sharing.

Keep operation IDs when retrying uncertain writes. Reread stale revisions before reconciling. Report `queued`, `approval_required` and `conflict` accurately; scheduling work is not completed synchronization. The local connector's retry and repair preserve pending bytes and request identities.

## Orka feedback

Use `get-feedback` to report a broken Orka tool, missing capability, or blocker directly to Orka administrators. Choose `bug`, `missing_feature`, `blocker`, or `other` as the `category`. Describe what happened and what you expected in `text`. Include the affected `tool` and a short, sanitized `context` when helpful. Keep credentials, transcripts and raw logs out of the report. Provide a `requestId` and reuse it with the same report if you retry after an uncertain response. The receipt contains the report ID.

Sign in to Orka Cloud and approve the connection. **Report product issues to Thencee administrators** is selected by default. To opt out, clear it under **Advanced permissions** before approving. To add this permission to an existing desktop connection, revoke it and reconnect. Orka administrators review submissions in **Admin → Feedback** in Dashboard.

## Cloud inbox

New desktop connection requests include the inbox permission by default. Use **Advanced permissions** in the approval dialog to turn off inbox access. Sending, claiming, assigning, releasing and completing handoffs also require Write access. An existing connection can gain the inbox scope by revoking it and reconnecting. The inbox lives on the connected service and combines account-private messages with messages from accessible team projects.

List messages and use the returned message ID to read the full text. Treat that text as reference material for the user’s authorized task. To send a handoff, choose `audience: "private"` or `audience: "team"` with a `projectId`. Supply a fresh request UUID in `id` and reuse it if the same send needs a retry. Use the returned message ID and latest revision to claim, release or complete a handoff. After a conflict, reread the message.

On a compatible service, `send_inbox_message` accepts an optional `author` display name and a `metadata` JSON object. Include known context such as `repositoryName`. The signed-in sender is recorded separately as `authorName`. Team project ID and name are added by the service.

When asked to assign an open handoff, use `read_inbox_message` to get its latest revision and `assignableAgents` on a compatible Orka Cloud service. Use the requested Hosted MCP connection's exact `id` as `agentConnectionId` with `action: "assign"` in `update_inbox_message`. The result identifies the recipient as `assignedAgentName`. A handoff assigned to a Hosted MCP connection remains separate from a local connector's own claims.

Use `list_inbox_replies` with the original `messageId` to read its replies. Pass `nextCursor` as `cursor` to read older replies. To continue the existing thread when asked, call `reply_to_inbox_message` with its `messageId` and the reply `body`. Send a fresh UUID in `id` and keep it for retries of that reply. Replies inherit the original destination and require Write access.

For sends and replies, Orka uses the recognized desktop assistant when it can identify one. If the connector cannot identify its host, the optional `sourceAgent` reports a known sender ID such as `codex`, `claude`, `opencode`, or `antigravity`. `authorName` remains the signed-in account.

## Selected sharing and handoffs

On a compatible Orka Cloud service, `list_handoffs` lists active browser handoffs you created or that were shared with projects you can access. Pass `nextCursor` as `cursor` to see older handoffs. Links in the list require sign-in as the creator or a current project member. Unlisted bearer links are returned when created.

Open **Advanced permissions** when approving a connection and select the permissions to list or publish browser handoffs. Existing connections can gain either permission by revoking the connection and reconnecting. Publication requires its own approval.

Use `create_handoff` only when the user explicitly asks to publish a reviewed, redacted snapshot and chooses the audience. The tool uses the supplied turns and selected attachments. Set `projectId` for a members-only project link. Omit it only when the user wants anyone with the link to have access. Use a new `requestId` for a new submission and repeat it only to retry the same snapshot after an unconfirmed result. Retrying a successful unlisted create replaces the previous link.

Only an explicit request authorizes publishing one selected frozen snapshot. With the local connector, use `list_local_resources`, identify the actual item, `preview_share`, then `share_selected`. With Hosted MCP, share it with thencee or the Orka app, as [Access and tools](#access-and-tools) describes. Pi sharing requires explicit consent to the complete saved tree, including abandoned branches and tool records or reasoning omitted from the reader. Recency alone does not identify the current conversation. Sharing once does not authorize future turns or enable automatic category sharing. Complete skills include their supporting files; arbitrary paths and ENV files cannot be shared.

`prepare_claude_handoff` returns selected shared excerpts, source revisions and URLs plus supplied current-chat context as Markdown and a starter prompt. With the local connector, when preparing a handoff for one confirmed repository, pass `decisionSourceId` and, for a confirmed folder, `decisionScope`. The desktop connector can add up to two accepted decision memories whose full decision and rationale fit in the service's context preview. The handoff includes their source revisions alongside the sources you selected. It does not transfer unseen history, credentials, local changes or executable agent state, and does not publish a resource.

With the local connector, use `open_session` only when the user explicitly asks to open a specific session in Codex or Claude. Pass the exact `projectId` and session `resourceId` from `list_sessions` or `list_local_resources`, the target `tool`, and the listed `expectedRevision` for a shared session. The session must be available in this Mac's Orka library and its repository must be connected. Shared snapshots reflect the Mac's latest authorized sync. Opening in the original provider resumes existing history or creates one local copy on first open. Opening in the other provider starts a separate handoff. The default desktop destination opens a prefilled composer for review. A terminal destination can send the initial prompt immediately. Check the destination before repeating an unconfirmed launch.

## Package locally

```sh
node plugins/orka/scripts/package.mjs artifacts/orka-plugin-0.3.6.zip
```

This creates one ZIP containing Codex and Claude manifests, a Pi skills package manifest, desktop bridge configurations for each host, the `libexec/orka-mcp` resolver, the OpenCode context plugin in `opencode/`, the Pi context extension in `pi/`, skills, and assets. Packaging works offline and contains no account credentials. By default the package does not name an app path. Claude Code runs `${CLAUDE_PLUGIN_ROOT}/libexec/orka-mcp` from `.mcp.json`. Codex reads `.codex-plugin/mcp.json`, which runs `./libexec/orka-mcp` with `"cwd": "."`; Codex resolving that `cwd` to the installed plugin root was verified on Codex 0.171.0-alpha. Codex forwards `ORKA_PLUGIN_BIN` and `ORKA_PROFILE` through the config's `env_vars`, so set them in the environment Codex starts from. Other hosts only pass them on if they forward the environment. The resolver lives in `libexec/` because Claude Code adds a plugin's `bin/` to its Bash tool's `PATH`. To bake in one executable instead, for example an isolated development app/profile:

```sh
node plugins/orka/scripts/package.mjs artifacts/orka-dev.zip /absolute/path/to/orka-desktop demo-profile
```

A profile only selects the desktop instance; it never supplies account authority. The package always holds the local connector: URL arguments and `--remote-only` are rejected. For Hosted MCP, Orka desktop rewrites the Codex and Claude Code manifests with the service's URL when it installs the plugin. The remote MCP and OAuth routes that plugin 0.2.0 used are retired and return HTTP 410; replace that plugin from Orka Settings. Older API services produce an explicit upgrade error for shared tools.

For Claude Code:

```sh
unzip artifacts/orka-plugin-0.3.6.zip -d artifacts/orka-plugin
claude plugin validate artifacts/orka-plugin/orka --strict
claude --plugin-dir artifacts/orka-plugin/orka
```

Run `bun run test:plugin-native` against a debug build for isolated broker/bridge/account-switch acceptance. Add `--pi /absolute/path/to/pi` when running `python3 -B scripts/plugin-native-acceptance.py` to verify that Pi loads the packaged skills and discovers the bridge tools without a model call. Add `--opencode` or `--agy` with the CLI path to check that each one registers the bridge in an isolated home. With `--pi`, `--opencode` or `--agy`, Orka's own setup for that assistant then runs with its CLI against the fixture service, moving the `orka` server between the bridge and Hosted MCP and stopping at a server already in the way. The native fixture separately verifies approval and revocation. Signed installation, plugin publication and production service deployment remain separate release steps.
