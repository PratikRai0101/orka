import { z } from "zod";
import { createMemoryToolArguments, updatePlanToolArguments } from "./mcp.js";

/**
 * The Hosted MCP tool list is a contract. The service lists the base tools,
 * get_skill_file, the three Only me aliases, get_session_tools and
 * get_sync_status to every connection. The grant only adds the conditional
 * tools (create_memory, update_plan, update_memory, get-feedback and the handoff tools), the
 * Inbox tools, the sign-in tool create_cli_login and sync, which needs write
 * access, and the service refuses any call outside the grant. It never serves
 * a reserved name. An alias is kept for older clients and runs its target with
 * audience "personal", which lists and reads the caller's Only me items. New
 * clients call the target. Reserved names are built in later phases.
 */
export type HostedMCPToolStatus = "canonical" | "alias" | "reserved";
export type HostedMCPToolEntry = {
  name: string;
  status: HostedMCPToolStatus;
  target?: string;
};
export const hostedMCPToolContract = [
  { name: "list_projects", status: "canonical" },
  { name: "get_project_context", status: "canonical" },
  { name: "search_resources", status: "canonical" },
  { name: "fetch_resource", status: "canonical" },
  { name: "read_project_resource", status: "canonical" },
  { name: "get_resource_history", status: "canonical" },
  { name: "compare_revisions", status: "canonical" },
  { name: "get_profile", status: "canonical" },
  { name: "list_team_members", status: "canonical" },
  { name: "list_sessions", status: "canonical" },
  { name: "get_session_tools", status: "canonical" },
  { name: "prepare_claude_handoff", status: "canonical" },
  { name: "list_skills", status: "canonical" },
  { name: "get_skill_file", status: "canonical" },
  { name: "list_requests", status: "canonical" },
  { name: "list_inbox_messages", status: "canonical" },
  { name: "read_inbox_message", status: "canonical" },
  { name: "list_inbox_replies", status: "canonical" },
  { name: "send_inbox_message", status: "canonical" },
  { name: "update_inbox_message", status: "canonical" },
  { name: "reply_to_inbox_message", status: "canonical" },
  { name: "create_memory", status: "canonical" },
  { name: "update_plan", status: "canonical" },
  { name: "get-feedback", status: "canonical" },
  { name: "list_handoffs", status: "canonical" },
  { name: "create_handoff", status: "canonical" },
  { name: "create_cli_login", status: "canonical" },
  { name: "sync", status: "canonical" },
  { name: "get_sync_status", status: "canonical" },
  { name: "list_private_items", status: "alias", target: "search_resources" },
  {
    name: "fetch_private_item",
    status: "alias",
    target: "read_project_resource",
  },
  { name: "get_private_skill_file", status: "alias", target: "get_skill_file" },
  { name: "update_memory", status: "canonical" },
] as const satisfies readonly HostedMCPToolEntry[];

// Project mutations use a current revision and a request ID that survives retries.
// This tool is offered by Hosted MCP only, so it is not in the desktop catalog.
const audience = z
  .enum(["team", "personal"])
  .describe("Defaults to team. Choose personal explicitly to save as Only me.")
  .optional();

export const hostedMCPCreateMemoryArguments = createMemoryToolArguments.extend({
  audience,
});
export const hostedMCPUpdatePlanArguments = updatePlanToolArguments.extend({
  audience,
});
export const hostedMCPUpdateMemoryArguments = z
  .object({
    projectId: z.uuid(),
    resourceId: z.uuid(),
    expectedRevision: z.number().int().positive(),
    requestId: z.uuid(),
    text: z.string().min(1).max(200000),
    title: z.string().trim().min(1).max(256).optional(),
    audience,
  })
  .strict();
