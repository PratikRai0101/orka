import { defaultProjectRules } from "@portable/protocol";
import { displayText } from "../library/resource-presentation.js";
import { invoke } from "../platform/product-command.js";
import type { FileManifestEntry } from "../reader/diff-model.js";
import { useWorkspaceQuery } from "../platform/use-workspace-query.js";
import type { KnowledgeRole, ProjectMember } from "../../types.js";
import type {
  AccessMode,
  AccessRule,
  ClassRule,
  EffectiveAccess,
  ProjectRules,
  ReviewRequest,
  RolePolicies,
} from "@portable/protocol";

export interface GovernanceCatalog {
  role?: "owner" | "admin" | "member";
  rolePolicies?: RolePolicies | null;
  // Adapted from the knowledge roles API contract; the next protocol vendor update replaces these fields.
  knowledgeRoles?: boolean;
  knowledgeRole?: KnowledgeRole | null;
  governed: boolean;
  owner: boolean;
  policyRevision: number;
  policy: ProjectRules;
  access: Record<string, EffectiveAccess>;
  members: ProjectMember[];
  pendingInvites?: {
    email: string;
    expiresAt: string;
    // Adapted from the knowledge roles API contract; the next protocol vendor update replaces this field.
    knowledgeRole?: KnowledgeRole | null;
  }[];
  memberRules: { userId: string; class: keyof ProjectRules; rule: ClassRule }[];
  resourceRules?: { resourceId: string; userId: string; rule: AccessRule }[];
  resourceCount: number;
  requests: ReviewRequest[];
  envSets?: { resourceId: string }[];
}
export interface InstallPreview {
  token: string;
  revision: number;
  dirty: boolean;
  before: Record<string, string>;
  after: Record<string, string>;
  beforeManifest?: FileManifestEntry[];
  afterManifest?: FileManifestEntry[];
  copies?: {
    path: string;
    files: Record<string, string>;
    manifest?: FileManifestEntry[];
  }[];
}
export type ProjectCall = <T>(
  action: string,
  input?: Record<string, unknown>,
) => Promise<T>;
export const governanceCall = <T>(
  action: string,
  input: Record<string, unknown>,
) => invoke<T>("governance_command", { action, input });
export function useGovernanceCatalog(
  projectId: string,
  revision?: number | string,
  enabled?: boolean,
) {
  return useWorkspaceQuery(
    ["governance-catalog", projectId],
    async () => {
      const catalog = await governanceCall<GovernanceCatalog>("catalog", {
        projectId,
      });
      if (!Array.isArray(catalog.members))
        throw new Error("The service returned an invalid member list.");
      return { ...catalog, requests: catalog.requests ?? [] };
    },
    null,
    revision,
    enabled,
  );
}
export const activationRules = {
  ...defaultProjectRules,
  env: { mode: "read", create: "suggest", canShare: false },
} satisfies ProjectRules & { env: ClassRule };

export const accessModes: AccessMode[] = [
  "hidden",
  "read",
  "suggest",
  "publish",
];
export const accessNames: Record<AccessMode, string> = {
  hidden: "No access",
  read: "View only",
  suggest: "Suggest changes",
  publish: "Can edit",
};
export const permissionSections: {
  id: string;
  label: string;
  classes: (keyof ProjectRules)[];
}[] = [
  {
    id: "memory",
    label: "Memories",
    classes: ["instructions", "memory"],
  },
  {
    id: "skill",
    label: "Skills",
    classes: ["skill"],
  },
  {
    id: "plan",
    label: "Plans",
    classes: ["plan"],
  },
  {
    id: "session",
    label: "Sessions",
    classes: ["session"],
  },
];
export const memberLabel = (
  id: string,
  user: string | null,
  members: GovernanceCatalog["members"] = [],
) => {
  const name = members.find((member) => member.id === id)?.name?.trim();
  return name
    ? `${displayText(name)}${id === user ? " (you)" : ""}`
    : id === user
      ? "You"
      : `Member ${id.slice(0, 8)}`;
};
export const memberRule = (
  catalog: GovernanceCatalog,
  member: string,
  category: keyof ProjectRules,
): ClassRule =>
  catalog.memberRules.find((r) => r.userId === member && r.class === category)
    ?.rule ?? catalog.policy[category];
