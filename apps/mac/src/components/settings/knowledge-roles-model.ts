import type {
  AccessMode,
  AccessRule,
  PolicyClass,
  ReviewRequest,
} from "@portable/protocol";
import type { KnowledgeRole } from "../../types.js";

// Adapted from the knowledge roles API contract; the next protocol vendor update replaces the types down to KnowledgeRoleChange.
export type KnowledgeRoleCategory = Exclude<PolicyClass, "env">;
export type KnowledgeRoleReason =
  "publish" | "create" | "suggest" | "read" | "hidden";
type Access = { mode: AccessMode; create: AccessMode };
export interface KnowledgeRoleSeatPreview {
  userId: string;
  role: "admin" | "member";
  access: Record<KnowledgeRoleCategory, Access>;
  reasons: Record<KnowledgeRoleCategory, KnowledgeRoleReason>;
  classified: KnowledgeRole;
  proposed: KnowledgeRole;
  gainsRead: KnowledgeRoleCategory[];
  gainsPublishing: KnowledgeRoleCategory[];
  losesSuggest: boolean;
  deletesToday: boolean;
  losesDelete: boolean;
  narrowedItems: string[];
}
export interface KnowledgeRolesPreview {
  seats: KnowledgeRoleSeatPreview[];
  pendingInvites: {
    email: string | null;
    expiresAt: string;
    knowledgeRole: KnowledgeRole | null;
  }[];
  resourceRules: { userId: string; resourceId: string; rule: AccessRule }[];
  accessRequests: ReviewRequest[];
  conversionHash: string;
  policyRevision: number;
}
export interface KnowledgeRolesConversion {
  operationId: string;
  knowledgeRoles: true;
  roles: { userId: string; knowledgeRole: KnowledgeRole }[];
  policyRevision: number;
}
export interface KnowledgeRoleChange {
  userId: string;
  knowledgeRole: KnowledgeRole;
  policyRevision: number;
}

const categories: KnowledgeRoleCategory[] = [
  "instructions",
  "memory",
  "skill",
  "plan",
  "session",
];
const categoryNames: Record<KnowledgeRoleCategory, string> = {
  instructions: "Project instructions",
  memory: "Memories",
  skill: "Skills",
  plan: "Plans",
  session: "Sessions",
};
const list = (words: string[]) =>
  words.length < 2
    ? words.join("")
    : `${words.slice(0, -1).join(", ")} and ${words[words.length - 1]}`;
const named = (items: KnowledgeRoleCategory[]) =>
  list(items.map((category) => categoryNames[category].toLowerCase()));

export function seatReason(seat: KnowledgeRoleSeatPreview) {
  const by = (reason: KnowledgeRoleReason) =>
    categories.filter((category) => seat.reasons[category] === reason);
  const publishes = by("publish"),
    adds = by("create");
  if (publishes.length || adds.length) {
    const text = [
      publishes.length && `publishes ${named(publishes)}`,
      adds.length && `adds ${named(adds)}`,
    ]
      .filter(Boolean)
      .join(", and ");
    return `${text[0].toUpperCase()}${text.slice(1)}.`;
  }
  const suggests = by("suggest");
  if (suggests.length) return `Suggests changes to ${named(suggests)}.`;
  return by("read").length ? "Reads only." : "No access to shared items.";
}

const losesDeletion = (seat: KnowledgeRoleSeatPreview, role: KnowledgeRole) =>
  seat.deletesToday && !(seat.role === "admin" && role === "contributor");

export function seatNotes(seat: KnowledgeRoleSeatPreview, role: KnowledgeRole) {
  const notes: string[] = [];
  if (seat.gainsRead.length)
    notes.push(
      `Will now read: ${seat.gainsRead.map((category) => categoryNames[category]).join(", ")}`,
    );
  if (role === "contributor" && seat.gainsPublishing.length)
    notes.push(`Gains publishing for ${named(seat.gainsPublishing)}`);
  if (role === "consumer" && seat.losesSuggest)
    notes.push("Can no longer suggest changes");
  if (role === "consumer" && seat.narrowedItems.length)
    notes.push(
      `Can no longer edit ${seat.narrowedItems.length === 1 ? "1 item" : `${seat.narrowedItems.length} items`} shared with them by a rule`,
    );
  if (losesDeletion(seat, role))
    notes.push("Can no longer delete shared items");
  return notes;
}

const twoNamesAndCountPastThree = (names: string[]) =>
  list(
    names.length > 3
      ? [...names.slice(0, 2), `${names.length - 2} others`]
      : names,
  );

export const differingRolesNotice = (names: string[]) =>
  names.length === 1
    ? `This project now uses knowledge roles. Your earlier confirmation went through, so the role for ${names[0]} differs from your last choice.`
    : `This project now uses knowledge roles. Your earlier confirmation went through, so the roles for ${twoNamesAndCountPastThree(names)} differ from your last choices.`;

export function mergeChoices(
  previous: KnowledgeRolesPreview,
  choices: Record<string, KnowledgeRole>,
  latest: KnowledgeRolesPreview,
) {
  return Object.fromEntries(
    latest.seats.map((seat) => {
      const before = previous.seats.find((item) => item.userId === seat.userId);
      const chosen = choices[seat.userId];
      return [
        seat.userId,
        before && chosen && chosen !== before.proposed ? chosen : seat.proposed,
      ];
    }),
  ) as Record<string, KnowledgeRole>;
}
