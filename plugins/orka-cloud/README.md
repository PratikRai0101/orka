# Orka Cloud Skills (Hosted MCP)

Remote-safe workflow skills for **Grok Bot**, **Claude**, **Codex**, and any Streamable HTTP MCP client connected to Orka Hosted MCP (`https://api.tryorka.ai/mcp/hosted` or `https://mcp.tryorka.ai/mcp`).

Unlike the Mac desktop plugin in `plugins/orka`, these skills require **no running Mac or Orka desktop app** and never call desktop-local tools (`get_connection_status`, `install_skill`, `share_selected`, or local sync tools).

## Connect Grok Bot

1. In Orka Dashboard (**Account → Cloud connections**), enable Hosted MCP for any team project you own (or enable Personal Cloud MCP reads).
2. Open **Grok Bot** → **Connect Apps → Add a custom connector** (or `grok.com/connectors`; team admins can provision centrally in `console.x.ai`).
3. Choose **Remote HTTPS**, enter a name (e.g. `Orka`), and paste your Hosted MCP URL:
   - `https://api.tryorka.ai/mcp/hosted` (or `https://mcp.tryorka.ai/mcp` when standalone routing is active)
   - Leave **HTTP headers** and **Client ID** blank.
4. Click **Add plugin** → **Connect**, sign in to your Orka Cloud account, select the projects (or Private Cloud) and data types to expose, and approve.
   - *Note:* When connecting from the Grok Bot macOS desktop app (`com.anysphere.sand`), the consent screen currently displays the client name as **Cursor** (`www.cursor.com`).
5. Revoke access at any time from Orka Dashboard under **Account → Cloud connections**.

## Included skills

| Skill | Use case | Hosted MCP tools used |
| --- | --- | --- |
| `orka-cloud-pr-review` | Review PRs/diffs using accepted project memories, plans, recent sessions, and revision history | `list_projects`, `get_project_context`, `search_resources`, `list_sessions`, `fetch_resource`, `get_resource_history`, `compare_revisions` |
| `orka-cloud-handoff` | Continue an IDE session (Claude Code / Codex) asynchronously in a cloud bot | `list_projects`, `list_sessions`, `fetch_resource`, `get_session_tools`, `list_private_items`, `fetch_private_item`, `prepare_claude_handoff` |
| `orka-cloud-onboarding` | Answer team questions or build an onboarding brief grounded in accepted project context | `list_projects`, `get_project_context`, `search_resources`, `fetch_resource`, `list_skills`, `list_team_members` |
| `orka-cloud-skills-bridge` | Discover and read revision-pinned team or Private Cloud skills in a cloud workspace | `list_projects`, `list_skills`, `get_skill_file`, `list_private_items`, `fetch_private_item`, `get_private_skill_file` |

If the user explicitly granted `propose_updates` on a team project, cloud routines may also propose new memories (`create_memory`) or plan updates (`update_plan`) through Orka's existing project permissions and owner review queue.
