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
export type ShareKind = "session" | "skill" | "memory";
export type ShareTo = "private" | "team";
export type ShareChoice = Record<ShareKind, { on: boolean; to: ShareTo }>;
export const shareKinds: ShareKind[] = ["session", "skill", "memory"];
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
  share?: ShareChoice;
  shareEach?: Record<string, ShareChoice>;
  perProject?: boolean;
  privateCloud?: boolean;
  at?: OnboardingPlace;
  reviewed?: boolean;
  completedAt?: string;
  deferred?: boolean;
  setup?: "team" | "solo";
  joinedProjectId?: string;
  agentsSkipped?: boolean;
  backgroundAsked?: boolean;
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

export function defaultShare(
  draft: Pick<OnboardingDraft, "setup" | "privateCloud">,
): ShareChoice {
  const everything = (to: ShareTo) => ({
    session: { on: true, to },
    skill: { on: true, to },
    memory: { on: true, to },
  });
  if (draft.privateCloud === false) return everything("team");
  if (draft.setup === "solo") return everything("private");
  return { ...everything("team"), session: { on: true, to: "private" } };
}

export function sharingPaths(draft: OnboardingDraft, path: string): string[] {
  const destination = (folder: string) => {
    const choice = draft.choices?.[folder];
    if (choice) return choice === "new" ? undefined : choice;
    return draft.projects.find((project) => project.path === folder)?.projectId;
  };
  const project = destination(path);
  if (!project) return [path];
  return [path, ...draft.selected.filter((folder) =>
    folder !== path && destination(folder) === project
  )];
}

export function shareFor(draft: OnboardingDraft, path?: string): ShareChoice {
  const defaults = draft.share ?? defaultShare(draft);
  if (!draft.perProject || !path) return defaults;
  const choices = sharingPaths(draft, path).map(
    (folder) => draft.shareEach?.[folder] ?? defaults,
  );
  const choice = { ...choices[0] };
  for (const kind of shareKinds) {
    const all = choices.map((share) => share[kind]);
    choice[kind] = {
      on: all.every((share) => share.on),
      to: all.every((share) => share.to === "team") ? "team" : "private",
    };
  }
  return choice;
}

export function nothingShared(draft: OnboardingDraft, paths: string[]) {
  const choices = draft.perProject
    ? paths.map((path) => shareFor(draft, path))
    : [shareFor(draft)];
  return choices.every((choice) =>
    shareKinds.every((kind) => !choice[kind].on),
  );
}

export type PromptSet = "a" | "b" | "c" | "d";
export const promptSets: Record<PromptSet, string[]> = {
  a: [
    "Use Thencee to find what my teammates decided about auth, then follow it in this change.",
    "Use Thencee to run our team’s review skill on my diff.",
    "Use Thencee to read the latest session on checkout and tell me what’s left to do.",
  ],
  b: [
    "Use Thencee to find what I decided about auth, then follow it in this change.",
    "Use Thencee to run my review skill on my diff.",
    "Use Thencee to read my latest session on checkout and tell me what’s left to do.",
  ],
  c: [
    "Use Thencee to save a memory about the tools and versions this project uses.",
    "Use Thencee to save a memory about an important decision from this session.",
    "Use Thencee to save a memory about a reusable practice we discovered.",
  ],
  d: [
    "Use Thencee to list the projects I’m connected to.",
    "Use Thencee to check that you can reach my library.",
  ],
};
export function promptSet(draft: OnboardingDraft): PromptSet {
  const chosen = readableSelection(draft);
  if (
    chosen.length > 0 &&
    nothingShared(
      draft,
      chosen.map((project) => project.path),
    )
  )
    return "d";
  if (chosen.length > 0 && chosen.every((project) => project.created))
    return "c";
  return draft.setup === "solo" ? "b" : "a";
}
export type AgentActivity = { call: boolean; read: boolean; write: boolean };
export function promptText(text: string, projectName?: string) {
  return projectName ? `${text} Save it in the "${projectName}" project.` : text;
}

export function promptActivity(set: PromptSet): keyof AgentActivity {
  return set === "c" ? "write" : set === "d" ? "call" : "read";
}
export const promptWorked = (set: PromptSet, seen: AgentActivity) =>
  seen[promptActivity(set)];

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
  home?: OnboardingDraft | null;
  location?: { ok: boolean; path: string; reason?: string };
}
export type OnboardingPlace =
  "sharing" | "agents" | "prompt" | "invite" | "welcome";
export type SyncState = "syncing" | "synced" | "offline" | "attention";
export const syncState = (
  draft: Pick<OnboardingDraft, "step" | "at" | "projects" | "selected">,
): SyncState | null => {
  if (!draft.at) return null;
  if (draft.step === "offline") return "offline";
  if (draft.step === "sync-error") return "attention";
  if (draft.step === "syncing" || draft.step === "retrying") return "syncing";
  if (draft.step !== "ready") return null;
  return draft.projects.some(
    (project) =>
      draft.selected.includes(project.path) &&
      (project.status === "error" || (project.issues?.length ?? 0) > 0),
  )
    ? "attention"
    : "synced";
};
export function firstSyncPill(info?: OnboardingInfo | null) {
  const state = info?.home && !info.active ? syncState(info.home) : null;
  return state === "syncing" || state === "attention" ? state : null;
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
