import { z } from "zod";
import type {
  AccessMode,
  AccessRule,
  PolicyClass,
  ReviewRequest,
} from "./governance.js";

/**
 * A seat's knowledge role: a contributor publishes to the team, a consumer
 * only reads. Access is the lowest of the role, the connection's grant and
 * any rule on the item. The Owner is always a contributor.
 */
export const knowledgeRole = z.enum(["contributor", "consumer"]);
export type KnowledgeRole = z.infer<typeof knowledgeRole>;
export const knowledgeRoleAssignment = z
  .object({ userId: z.uuid(), knowledgeRole })
  .strict();
export type KnowledgeRoleAssignment = z.infer<typeof knowledgeRoleAssignment>;
/** One role for every current seat except the Owner's. */
export const knowledgeRoleAssignments = z
  .array(knowledgeRoleAssignment)
  .max(10_000);

/** Input of the `knowledge-roles-confirm` governance action. */
export const knowledgeRolesConfirmInput = z
  .object({
    projectId: z.uuid(),
    expectedPolicyRevision: z.number().int().min(0),
    operationId: z.uuid(),
    conversionHash: z.string().regex(/^[a-f0-9]{64}$/),
    roles: knowledgeRoleAssignments,
  })
  .strict();
export type KnowledgeRolesConfirmInput = z.infer<
  typeof knowledgeRolesConfirmInput
>;
/** Input of the `knowledge-role` governance action, which changes one seat. */
export const knowledgeRoleChangeInput = z
  .object({
    projectId: z.uuid(),
    expectedPolicyRevision: z.number().int().min(0),
    userId: z.uuid(),
    knowledgeRole,
  })
  .strict();
export type KnowledgeRoleChangeInput = z.infer<typeof knowledgeRoleChangeInput>;
/**
 * Body of `POST /v2/projects`. A client that sees the `knowledgeRoles`
 * capability can send `knowledgeRoles: 1`: the project then starts with
 * resource permissions and knowledge roles, and its Owner contributes.
 * Without it the project keeps role policies until its Owner converts it.
 */
export type ProjectCreationInput = {
  name: string;
  governance?: 1;
  remoteKey?: string;
  requestId?: string;
  rolePolicies?: 1;
  knowledgeRoles?: 1;
};

/** The categories that decide a seat's role. */
export type KnowledgeRoleCategory = PolicyClass;
/**
 * Why a category does or does not make a seat a contributor: `publish` and
 * `create` do; `suggest`, `read` and `hidden` do not.
 */
export type KnowledgeRoleReason =
  "publish" | "create" | "suggest" | "read" | "hidden";
export type KnowledgeRoleSeatPreview = {
  userId: string;
  role: "admin" | "member";
  /** The seat's access to each category before the conversion. */
  access: Record<PolicyClass, { mode: AccessMode; create: AccessMode }>;
  reasons: Record<KnowledgeRoleCategory, KnowledgeRoleReason>;
  /** The role the seat's current access gives. */
  classified: KnowledgeRole;
  /** The role chosen when the seat was invited, or else `classified`. */
  proposed: KnowledgeRole;
  /** As a contributor, the seat newly publishes in these categories. */
  gainsPublishing: KnowledgeRoleCategory[];
  /**
   * The seat can't read these categories today and will in either role: the
   * conversion removes category read restrictions. Rules on single items still
   * apply.
   */
  gainsRead: KnowledgeRoleCategory[];
  /** As a consumer, the seat can no longer suggest changes. */
  losesSuggest: boolean;
  /**
   * The seat can delete shared content today. With role policies, only an
   * Admin who publishes can. Without them, a seat deletes the items it may
   * publish, except a teammate's session, and its own sessions and plans when
   * it may add them. A converted project lets only the Owner and Admins who
   * contribute delete, so the seat keeps this only as an Admin made a
   * contributor.
   */
  deletesToday: boolean;
  /**
   * The seat can delete shared content today and can't with the proposed role.
   * A converted project lets only the Owner and Admins who contribute delete.
   */
  losesDelete: boolean;
  /** As a consumer, these items' rules let the seat suggest or publish today. */
  narrowedItems: string[];
};
/** Result of the `knowledge-roles-preview` governance action. */
export type KnowledgeRolesPreview = {
  seats: KnowledgeRoleSeatPreview[];
  /** A pending invite without a role joins a converted project as a consumer. */
  pendingInvites: {
    email: string | null;
    expiresAt: string;
    knowledgeRole: KnowledgeRole | null;
  }[];
  /** Every rule on an item stays and still caps the seat's access to it. */
  resourceRules: { userId: string; resourceId: string; rule: AccessRule }[];
  /** These go stale when the conversion changes the policy revision. */
  accessRequests: ReviewRequest[];
  conversionHash: string;
  policyRevision: number;
};
/** Result of the `knowledge-roles-confirm` governance action. */
export type KnowledgeRolesConversion = {
  operationId: string;
  knowledgeRoles: true;
  roles: KnowledgeRoleAssignment[];
  policyRevision: number;
};
/** Result of the `knowledge-role` governance action. */
export type KnowledgeRoleChange = {
  userId: string;
  knowledgeRole: KnowledgeRole;
  policyRevision: number;
};
