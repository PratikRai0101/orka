---
name: orka-cloud-onboarding
description: Answer project questions or build a grounded onboarding brief in a cloud agent or team bot using accepted Orka memories, plans, skills, and project metadata.
---

# Answer questions and onboard with Orka Cloud

Use Orka Hosted MCP tools directly. If Orka tools are unavailable or a project is missing from `list_projects`, explain that the project owner or user must enable Hosted MCP access in Orka Dashboard rather than inventing answers.

1. Call `list_projects` to identify the project ID and repository `sources`. Call `list_team_members` (when available) if ownership or contact context helps answer the question.
2. Read accepted project context:
   - Call `get_project_context` for core instructions, memories, and plans, scoping by `sourceId` when the project contains multiple repositories.
   - Call `search_resources` for topic-specific queries, following `nextCursor` when needed.
   - Call `list_skills` (if granted) to include reusable team workflows available for the project.
   - Call `fetch_resource` on the top matching items before making specific claims.
3. Deliver a concise, well-cited answer or onboarding brief:
   - Cite returned Orka URLs and revisions/dates when freshness matters.
   - Clearly separate verified facts from Orka sources, inferences, and gaps (reading a plan does not prove the work shipped).
   - Never expose secrets or assume access to local files or ENVs that Orka excludes from cloud reads.
