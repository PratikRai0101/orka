import type { ProjectSharing } from "../../types.js";
import { defaultSharing } from "../projects/project-sharing.js";
export { defaultSharing } from "../projects/project-sharing.js";
export type OnboardingStep =
  | "location"
  | "profile"
  | "discover"
  | "scanning"
  | "empty"
  | "access-error"
  | "folder"
  | "partial-access"
  | "select"
  | "review"
  | "syncing"
  | "retrying"
  | "ready"
  | "offline"
  | "sync-error"
  | "background"
  | "background-off"
  | "finish-setup"
  | "invite"
  | "claude"
  | "codex"
  | "setup"
  | "projects"
  | "sharing"
  | "agents"
  | "prompt"
  | "welcome";
export interface AccountProfile {
  displayName: string;
  email?: string;
  jobRole?: string | null;
  avatarUrl?: string | null;
  avatarData?: string | null;
  avatarPreview?: string | null;
  agents?: string[] | null;
  company?: string | null;
  supported?: boolean;
  detailsSupported?: boolean;
  agentsSupported?: boolean;
  revision?: string;
  pending?: boolean;
  offline?: boolean;
}
export interface PendingInvite {
  projectId: string;
  projectName: string;
  inviterName?: string | null;
  members?: number;
  expiresAt?: string;
}
export interface DiscoveredProject {
  path: string;
  displayPath: string;
  name: string;
  sources: ("claude" | "codex")[];
  readable?: boolean;
  alreadyConnected?: boolean;
  lastActiveAt?: number;
  sessions?: number;
  // Older drafts stored counts without recording whether the scan completed.
  sessionsPartial?: boolean;
  // GitHub-style `owner/repo` from the checkout's remote.
  repository?: string;
  // Drafts saved before 0.3.16 have no relevance score.
  relevance?: number;
  worktrees?: number;
  worktreePaths?: string[];
  linkedWorktreePaths?: string[];
  folderPick?: boolean;
  created?: boolean;
  pendingChanges?: number;
  projectId?: string;
  status?:
    | "creating"
    | "connecting"
    | "scanning"
    | "syncing"
    | "scheduled"
    | "synced"
    | "error"
    | "skipped";
  error?: string;
  issues?: { error: string; item?: string }[];
  conflicts?: number;
  reviewPending?: number;
  syncStartsAt?: number | null;
}
export interface ProjectMatch {
  id: string;
  name: string;
  role: "owner" | "member";
  lastSyncAt?: string;
  sourceId?: string | null;
  sources?: { id: string; name: string; removedAt?: string | null }[];
}
export interface OnboardingDraft {
  step: OnboardingStep;
  projects: DiscoveredProject[];
  selected: string[];
  folder: string;
  sharing: ProjectSharing;
  choices?: Record<string, string>;
  sourceChoices?: Record<string, string>;
  catalog?: ProjectMatch[];
  matches?: Record<
    string,
    {
      remoteKey?: string;
      projects?: ProjectMatch[];
      requiresChoice?: boolean;
      suggestedId?: string | null;
      connectedId?: string | null;
      connectedName?: string | null;
    }
  >;
  reviewed?: boolean;
  completedAt?: string;
  deferred?: boolean;
  setup?: "team" | "solo";
  joinedProjectId?: string;
  agentsSkipped?: boolean;
}
/** Unknown activity sorts last. External history can exceed the JavaScript Date range. */
export function activityTime(value?: number): number {
  return typeof value === "number" &&
    value > 0 &&
    value <= 8_640_000_000_000_000
    ? value
    : 0;
}

const day = 86_400_000;
const shortDate = new Intl.DateTimeFormat("en-US", {
  month: "short",
  day: "numeric",
});
const datedYear = new Intl.DateTimeFormat("en-US", {
  month: "short",
  day: "numeric",
  year: "numeric",
});

export function lastActive(value: number | undefined, now: Date) {
  const time = activityTime(value);
  if (!time) return "";
  const minutes = Math.floor(Math.max(0, now.getTime() - time) / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes}m ago`;
  if (minutes < 24 * 60) return `${Math.floor(minutes / 60)}h ago`;
  const then = new Date(time);
  const days = Math.round(
    (new Date(now.getFullYear(), now.getMonth(), now.getDate()).getTime() -
      new Date(then.getFullYear(), then.getMonth(), then.getDate()).getTime()) /
      day,
  );
  if (days <= 1) return "Yesterday";
  if (days < 7) return `${days}d ago`;
  return (
    then.getFullYear() === now.getFullYear() ? shortDate : datedYear
  ).format(then);
}

export function projectLine(project: DiscoveredProject, now: Date) {
  if (project.readable === false)
    return `${project.displayPath} · Needs access`;
  if (project.created) return `${project.displayPath} · New folder`;
  const sessions = project.sessions ?? 0;
  const exact = project.sessionsPartial === false;
  return [
    project.displayPath,
    sessions > 0 &&
      `${sessions}${exact ? "" : "+"} ${sessions === 1 && exact ? "session" : "sessions"}`,
    lastActive(project.lastActiveAt, now),
  ]
    .filter(Boolean)
    .join(" · ");
}

export function rankedProjects(projects: DiscoveredProject[]) {
  return [...projects].sort(
    (a, b) =>
      activityTime(b.lastActiveAt) - activityTime(a.lastActiveAt) ||
      (b.relevance ?? 0) - (a.relevance ?? 0) ||
      (b.pendingChanges ?? 0) - (a.pendingChanges ?? 0) ||
      a.name.localeCompare(b.name) ||
      a.path.localeCompare(b.path),
  );
}

export function readableSelection(draft: OnboardingDraft) {
  const selected = new Set(draft.selected);
  return draft.projects.filter(
    (project) => project.readable !== false && selected.has(project.path),
  );
}

export function destinationCandidates(
  draft: Pick<OnboardingDraft, "catalog" | "matches">,
  path: string,
): ProjectMatch[] {
  return draft.matches?.[path]?.projects ?? draft.catalog ?? [];
}

export function suggestedSource(
  project: ProjectMatch | undefined,
  folderName: string,
) {
  if (project?.sourceId) return project.sourceId;
  const sources = (project?.sources ?? []).filter(
    (source) => !source.removedAt,
  );
  if (sources.length === 1) return sources[0].id;
  const matches = sources.filter((source) => source.name === folderName);
  return matches.length === 1 ? matches[0].id : undefined;
}

export interface OnboardingInfo {
  active: boolean;
  draft?: OnboardingDraft | null;
  setup?: OnboardingDraft | null;
  location?: { ok: boolean; path: string; reason?: string };
}
export const initialDraft: OnboardingDraft = {
  step: "profile",
  projects: [],
  selected: [],
  folder: "",
  sharing: defaultSharing,
};
export const frameForStep: Partial<Record<OnboardingStep, string>> = {
  location: "716:3798",
  profile: "706:4670",
  discover: "704:4613",
  scanning: "707:5488",
  empty: "714:3292",
  "access-error": "714:3048",
  folder: "714:2949",
  "partial-access": "714:3167",
  select: "706:5279",
  review: "706:5085",
  syncing: "708:5763",
  retrying: "708:5763",
  ready: "708:5870",
  offline: "715:3270",
  "sync-error": "715:3418",
  background: "734:6308",
  "background-off": "716:3249",
  "finish-setup": "716:3036",
  invite: "709:5983",
  claude: "716:3402",
  codex: "716:3526",
};
