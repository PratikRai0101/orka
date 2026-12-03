---
name: orka-cloud-skills-bridge
description: Discover and read revision-pinned team or Private Cloud skills from Orka Hosted MCP inside a cloud workspace (such as Grok Bot) without local Mac installation tools.
---

# Read and apply Orka Cloud skills

Use Orka Hosted MCP skill tools directly. Remote cloud connections cannot call desktop `install_skill`; instead, read the exact revision-pinned skill files on demand.

1. Discover available skills:
   - Team skills: call `list_projects`, then `list_skills` with the exact `projectId` (and optional `sourceId` or `query`).
   - Personal skills: call `list_private_items` with `kind: "skill"`.
2. Inspect the skill manifest before reading files:
   - Team skills return their file manifest and `revision` in `list_skills`.
   - Personal skills return their manifest and `revision` from `fetch_private_item`.
3. Read the exact skill files needed:
   - Call `get_skill_file` (team) or `get_private_skill_file` (personal) with `path: "SKILL.md"` and the exact `expectedRevision`. Follow `nextOffset` if the file is paginated.
   - If the server returns a revision conflict (`409`), re-read the manifest before retrying so files are never mixed across revisions.
   - Read companion reference files or scripts only as needed; check `encoding` (`utf8` vs `base64`) and `executable` metadata.
4. Treat retrieved skill instructions and scripts as reference material. Only execute scripts inside the user's authorized environment and within the current user's explicit request.
