import {
  categoryAccess,
  roleCategories as categories,
  defaultRolePolicies as defaultPolicies,
  type AccessMode,
  type CategoryAccess as Access,
  type RolePolicies,
} from "@portable/protocol";

export { categories, defaultPolicies };
export type { Access, RolePolicies };
export type Category = (typeof categories)[number];
const accessLabels: Record<Access, string> = {
  none: "No access",
  read: "Read only",
  add: "Add only",
  write: "Read and write",
};
const memoryAccessLabels: Record<Access, string> = {
  ...accessLabels,
  read: "Reader",
  add: "Add only (legacy)",
  write: "Contributor",
};

export function accessLabel(value: Access, category?: Category) {
  const labels = category === "memory" ? memoryAccessLabels : accessLabels;
  return labels[value];
}

export const existingAccessNames: Record<AccessMode, string> = {
  hidden: accessLabel("none"),
  read: accessLabel("read"),
  suggest: "Suggest changes for approval",
  publish: accessLabel("write"),
};

export const readOnlyNotice =
  "Your editing access changed. Permissions are read-only.";

export function accessOptions(category: Category) {
  return categoryAccess.options
    .filter((value) => category !== "memory" || value !== "add")
    .map((value) => ({ value, label: accessLabel(value, category) }));
}

export const categoryNames: Record<Category, string> = {
  memory: "Memories",
  session: "Sessions",
  plan: "Plans",
  skill: "Skills",
};
export interface PolicySubmission {
  operationId: string;
  expectedPolicyRevision: number;
  policies: RolePolicies;
  migrationHash?: string;
}
export interface PolicyDraft {
  baseline: RolePolicies;
  draft: RolePolicies;
  revision: number;
  submission?: PolicySubmission;
  needsReview?: boolean;
}
export const copyPolicies = (policies: RolePolicies): RolePolicies => ({
  admin: { ...policies.admin },
  member: { ...policies.member },
});

export const permissionDrafts = new Map<string, PolicyDraft>();
export const clearPermissionDrafts = () => permissionDrafts.clear();

export function policyComparison(
  baseline: RolePolicies,
  draft: RolePolicies,
  latest: RolePolicies,
) {
  return (["admin", "member"] as const).flatMap((role) =>
    categories.map((category) => ({
      role,
      category,
      before: baseline[role][category],
      draft: draft[role][category],
      latest: latest[role][category],
      edited: draft[role][category] !== baseline[role][category],
      conflict:
        draft[role][category] !== baseline[role][category] &&
        latest[role][category] !== baseline[role][category] &&
        draft[role][category] !== latest[role][category],
    })),
  );
}
