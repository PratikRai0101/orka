import { z } from "zod";
import { knowledgeRole } from "./knowledge-roles.js";

/**
 * The response of `POST /v2/join`, for a new member and for one who already
 * belonged to the project. `knowledgeRole` is null until the project converts
 * to knowledge roles. `hostedMcpEnabled` says the project's Owner lets
 * assistants reach it through Hosted MCP, and is false on a server without
 * Hosted MCP. Servers before browser join returned only `id`.
 */
export const projectJoinResponse = z.object({
  id: z.uuid(),
  name: z.string(),
  knowledgeRole: knowledgeRole.nullable(),
  hostedMcpEnabled: z.boolean(),
});
export type ProjectJoinResponse = z.infer<typeof projectJoinResponse>;

/**
 * The `update_projects` action of `POST /v2/hosted-mcp/connections`, which
 * only the Dashboard sends. `projectIds` is the complete list of team projects
 * the owner of connection `id` confirmed, each once. The server checks them as
 * consent does, replaces the connection's projects and consents again to every
 * listed one. When supplied, `expectedProjectIds` is the project list the
 * Dashboard displayed. A stale list produces a conflict. A successful save
 * answers `{ projectIds }`, the list it stored.
 */
export const hostedMCPConnectionProjectsUpdate = z
  .object({
    action: z.literal("update_projects"),
    id: z.uuid(),
    projectIds: z.array(z.uuid()).max(100),
    expectedProjectIds: z.array(z.uuid()).max(100).optional(),
  })
  .strict()
  .superRefine((input, ctx) => {
    for (const ids of [input.projectIds, input.expectedProjectIds ?? []]) {
      if (new Set(ids.map((id) => id.toLowerCase())).size !== ids.length)
        ctx.addIssue({ code: "custom", message: "Duplicate project ID" });
    }
  });
export type HostedMCPConnectionProjectsUpdate = z.infer<
  typeof hostedMCPConnectionProjectsUpdate
>;
