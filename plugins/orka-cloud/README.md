# Orka Cloud Skills (Hosted MCP)

Remote-safe workflow skills for **Grok Bot**, **Claude**, **Codex**, and any Streamable HTTP MCP client connected to Orka Hosted MCP (`https://api.thencee.com/mcp/hosted` or `https://mcp.thencee.com/mcp`).

Unlike the Mac desktop plugin in `plugins/orka`, these skills require **no running Mac or Orka desktop app** and never call desktop-local tools (`get_connection_status`, `install_skill`, `share_selected`, or local sync tools).

## Connect Grok Bot

1. In Orka Dashboard (**Account → Cloud connections**), enable Hosted MCP for any team project you own (or enable Personal Cloud MCP reads).
2. In a Grok client that supports custom remote MCP connections, add Orka using the Hosted MCP URL supplied by your Orka administrator.
3. Start the connection and verify the client identity on the Orka consent screen. If you expected Grok and see Cursor or another client, cancel and confirm the connector configuration with your administrator.
4. Select the intended projects and data types, then approve the verified client.
5. Revoke access at any time from Orka Dashboard under **Account → Cloud connections**.

## Included skills

Open the linked skill file in your workspace. Connecting Hosted MCP grants access to tools. The client must load the workflow separately. Discover tools for the current connection before following a step that uses an optional capability.

| Skill                                                                  | Use case                                                                                       | Hosted MCP tools (availability varies by connection)                                                                                                                                                                                                                                     |
| ---------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| [`orka-cloud-pr-review`](skills/orka-cloud-pr-review/SKILL.md)         | Review PRs/diffs using accepted project memories, plans, recent sessions, and revision history | `list_projects`, `get_project_context`, `search_resources`, `list_sessions`, `fetch_resource`, `get_resource_history`, `compare_revisions`                                                                                                                                               |
| [`orka-cloud-handoff`](skills/orka-cloud-handoff/SKILL.md)             | Continue a shared session or send, reply to, or assign an Inbox handoff                        | `list_projects`, `list_sessions`, `fetch_resource`, `get_session_tools`, `list_private_items`, `fetch_private_item`, `prepare_claude_handoff`, `list_inbox_messages`, `read_inbox_message`, `send_inbox_message`, `list_inbox_replies`, `reply_to_inbox_message`, `update_inbox_message` |
| [`orka-cloud-onboarding`](skills/orka-cloud-onboarding/SKILL.md)       | Answer team questions or build an onboarding brief grounded in accepted project context        | `list_projects`, `get_project_context`, `search_resources`, `fetch_resource`, `list_skills`, `list_team_members`                                                                                                                                                                         |
| [`orka-cloud-skills-bridge`](skills/orka-cloud-skills-bridge/SKILL.md) | Discover and read revision-pinned team or Only me skills in a cloud workspace                  | `list_projects`, `list_skills`, `get_skill_file`, `list_private_items`, `fetch_private_item`, `get_private_skill_file`                                                                                                                                                                   |

If the user explicitly granted `propose_updates` on a team project, cloud routines may also propose new memories (`create_memory`) or plan updates (`update_plan`) through Orka's existing project permissions and owner review queue.
