import { z } from "zod";
import { knowledgeRole } from "./knowledge-roles.js";

const project = { projectId: z.uuid() };
const seat = { ...project, seatId: z.uuid() };
const request = { requestId: z.uuid() };

// POST /v2/projects/agent-seats using a human account's access token.
// The request ID deduplicates a create or key issuance by the acting account.
export const agentSeatAction = z.discriminatedUnion("action", [
  z
    .object({
      ...project,
      ...request,
      action: z.literal("create"),
      name: z.string().trim().min(1).max(100),
      knowledgeRole,
    })
    .strict(),
  z
    .object({
      ...seat,
      ...request,
      action: z.literal("issue-key"),
      write: z.boolean(),
    })
    .strict(),
  z
    .object({ ...seat, action: z.literal("revoke-key"), keyId: z.uuid() })
    .strict(),
  z.object({ ...seat, action: z.literal("revoke-seat") }).strict(),
]);
export type AgentSeatAction = z.infer<typeof agentSeatAction>;

export const agentSeatKey = z
  .object({
    id: z.uuid(),
    seatId: z.uuid(),
    issuedBy: z.uuid(),
    resource: z.url(),
    write: z.boolean(),
    createdAt: z.iso.datetime(),
    revokedAt: z.iso.datetime().nullable(),
  })
  .strict();
export type AgentSeatKey = z.infer<typeof agentSeatKey>;

export const agentSeat = z
  .object({
    id: z.uuid(),
    projectId: z.uuid(),
    sponsorId: z.uuid(),
    name: z.string(),
    knowledgeRole: knowledgeRole.nullable(),
    createdAt: z.iso.datetime(),
    revokedAt: z.iso.datetime().nullable(),
  })
  .strict();
export type AgentSeat = z.infer<typeof agentSeat>;

// A key's Bearer credential is present only on its first issuance. Retrying
// after a lost response returns the key ID so the caller can revoke it.
export type AgentSeatActionResult =
  { seat: AgentSeat } | { key: AgentSeatKey; credential?: string };

// GET /v2/projects/agent-seats?projectId=… lists metadata for management.
export type AgentSeatList = { seats: (AgentSeat & { keys: AgentSeatKey[] })[] };
