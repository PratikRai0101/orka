import type {
  Project,
  Snapshot,
  SyncQueueEntry,
  SyncReceipt,
} from "../../types.js";
import { isConsumer } from "../access/knowledge-roles.js";
import { projectLabel } from "../workspace/project-navigation.js";
import { homeRelativePath } from "../projects/project-sources.js";
import { recoveryEpisodes, type RecoveryEpisode } from "./session-recovery.js";
import {
  isOnlyMeSkillIssue,
  isSkillConflictMessage,
  scanTarget,
  workspaceAttention,
  type AttentionItem,
} from "./sync-attention.js";
import {
  isFolderError,
  isTerminalUploadError,
  localOnlyReason,
  writeError,
} from "./sync-issues.js";
import {
  firstSyncLabel,
  lastSyncLabel,
  queueStateLabel,
  retryIn,
  queueScheduleTitle,
} from "./sync-queue.js";
import {
  awaitsChoice,
  needsChoice,
  receiptStatus,
  receiptTitles,
} from "./sync-receipts.js";

export type NowState =
  | { kind: "signedOut" }
  | { kind: "syncOff" }
  | { kind: "accountError"; error: string; nextTry: number | null }
  | { kind: "offline" }
  | { kind: "stopping"; projectName: string; item: string | null }
  | {
      kind: "transfer";
      projectName: string | null;
      direction: "upload" | "download" | null;
      label: string;
      completed: number;
      total: number;
      item: string | null;
      stop: string | null;
    }
  | {
      kind: "checking";
      label: string;
      detail: string;
      projectName: string | null;
      stop: string | null;
    }
  | { kind: "queued"; count: number }
  | { kind: "scheduled"; startsAt: number }
  | { kind: "waiting"; retryAt: number }
  | { kind: "pending"; count: number }
  | { kind: "connecting" }
  | { kind: "neverSynced" }
  | { kind: "upToDate"; lastSync: string; projects: number };

export type SyncPanelAction =
  | { kind: "syncNow" }
  | { kind: "cancel"; projectId: string }
  | { kind: "turnOn" }
  | { kind: "signIn" }
  | { kind: "copyPath"; path: string }
  | { kind: "retryUploads"; projectId: string }
  | { kind: "rescanProject"; projectId: string }
  | { kind: "reconnect"; projectId: string; sourceId?: string; path?: string }
  | { kind: "open"; projectId: string; resourceId: string }
  | { kind: "review"; projectId: string; item: AttentionItem }
  | { kind: "reviewUpload"; uploadId: string }
  | { kind: "requests"; projectId: string }
  | { kind: "dismissError" }
  | { kind: "refresh" };

const navigations = new Set<SyncPanelAction["kind"]>([
  "signIn",
  "open",
  "review",
  "reviewUpload",
  "requests",
]);
export const leavesPanel = (action: SyncPanelAction) =>
  navigations.has(action.kind);

export type PanelIcon =
  | "upload"
  | "download"
  | "sync"
  | "pending"
  | "ring"
  | "check"
  | "clock"
  | "wifiOff"
  | "info"
  | "cloudOff";

export interface NowView {
  icon: PanelIcon;
  tone?: "amber";
  heading: string;
  detail: string;
  action: {
    label: string;
    accessibleLabel?: string;
    run: SyncPanelAction | null;
  } | null;
  progress?: { label: string; completed: number; total: number };
}

const syncNow = { label: "Sync now", run: { kind: "syncNow" } } as const;
const stop = (projectId: string | null, projectName: string | null) => ({
  label: "Stop",
  accessibleLabel: projectName ? `Stop sync for ${projectName}` : undefined,
  run: projectId ? ({ kind: "cancel", projectId } as const) : null,
});
const count = (n: number, one: string, many: string) =>
  `${n} ${n === 1 ? one : many}`;

const nowViews: {
  [K in NowState["kind"]]: (
    state: Extract<NowState, { kind: K }>,
    now: number,
  ) => NowView;
} = {
  signedOut: () => ({
    icon: "info",
    heading: "Signed out",
    detail: "Sign in to sync your projects",
    action: { label: "Sign in", run: { kind: "signIn" } },
  }),
  syncOff: () => ({
    icon: "sync",
    heading: "Sync is off",
    detail: "Background sync is off",
    action: { label: "Turn on", run: { kind: "turnOn" } },
  }),
  accountError: ({ error, nextTry }, now) => ({
    icon: "cloudOff",
    tone: "amber",
    heading: "Can’t connect",
    detail:
      nextTry === null ? error : `${error} · Next try ${retryIn(nextTry, now)}`,
    action: { label: "Retry", run: { kind: "syncNow" } },
  }),
  offline: () => ({
    icon: "wifiOff",
    heading: "Offline",
    detail: "Changes sync when you’re back online",
    action: null,
  }),
  stopping: ({ projectName, item }) => ({
    icon: "ring",
    heading: "Stopping…",
    detail: `${projectName} · Finishing ${item ?? "the current step"}`,
    action: stop(null, projectName),
  }),
  transfer: (state) => ({
    icon: state.direction ?? "sync",
    heading: state.label,
    detail: [
      state.projectName,
      `${state.completed} of ${state.total} ${
        state.direction === "download" ? "updates" : "changes"
      }`,
      state.item,
    ]
      .filter(Boolean)
      .join(" · "),
    progress: {
      label: state.label,
      completed: state.completed,
      total: state.total,
    },
    action: stop(state.stop, state.projectName),
  }),
  checking: ({ label, detail, stop: project, projectName }) => ({
    icon: "ring",
    heading: label,
    detail,
    action: stop(project, projectName),
  }),
  queued: ({ count: n }) => ({
    icon: "pending",
    heading: "Sync queued",
    detail: `${count(n, "project", "projects")} waiting to sync`,
    action: syncNow,
  }),
  scheduled: ({ startsAt }, now) => ({
    icon: "clock",
    heading: "First sync scheduled",
    detail: firstSyncLabel(startsAt, now),
    action: null,
  }),
  waiting: ({ retryAt }, now) => ({
    icon: "clock",
    tone: "amber",
    heading: "Waiting to retry",
    detail: `Retry ${retryIn(retryAt, now)}`,
    action: syncNow,
  }),
  pending: ({ count: n }) => ({
    icon: "pending",
    heading: `${count(n, "change", "changes")} waiting`,
    detail: `${n === 1 ? "It uploads" : "They upload"} on the next sync`,
    action: syncNow,
  }),
  connecting: () => ({
    icon: "clock",
    heading: "Connecting…",
    detail: "Sync starts once Thencee reaches your account",
    action: null,
  }),
  neverSynced: () => ({
    icon: "check",
    heading: "Connected",
    detail: "Not synced yet",
    action: syncNow,
  }),
  upToDate: ({ lastSync, projects }, now) => ({
    icon: "check",
    heading: "Up to date",
    detail: `${lastSyncLabel(lastSync, now)} · ${count(projects, "project", "projects")}`,
    action: syncNow,
  }),
};

export const presentNow = (state: NowState, now: number): NowView =>
  (nowViews[state.kind] as (state: NowState, now: number) => NowView)(
    state,
    now,
  );

interface Subjects {
  conflict: { projectId: string; item: AttentionItem };
  skillCopies: { projectId: string; item: AttentionItem };
  sharedVersionChanged: {
    projectId: string;
    item: AttentionItem;
    uploadId: string;
  };
  queuedUpload: { projectId: string; item: AttentionItem; uploadId: string };
  request: { projectId: string; item: AttentionItem; reason: string };
  review: { projectId: string; item: AttentionItem; reason: string };
  folder: {
    projectId: string;
    heading: string;
    path: string;
    sourceId?: string;
  };
  uploadFailed: { projectId: string; item: AttentionItem; error: string };
  uploadRejected: { projectId: string; item: AttentionItem; error: string };
  tooLarge: { projectId: string; item: AttentionItem };
  unsupported: { projectId: string; item: AttentionItem };
  linkedFile: { projectId: string; item: AttentionItem };
  issue: { projectId: string; item: AttentionItem; error: string };
  onlyMeSkill: { heading: string; error: string };
  projectIssue: { projectId: string; heading: string; error: string };
  unindexedFile: { heading: string; reason: string; path?: string };
  setupError: { name: string; error: string };
  actionError: { title: string; error: string };
  refreshError: { error: string };
}
export type RowKind = keyof Subjects;

const open = ({
  projectId,
  item,
}: {
  projectId: string;
  item: AttentionItem;
}) =>
  item.resourceId
    ? ({ kind: "open", projectId, resourceId: item.resourceId } as const)
    : null;
const review = ({
  projectId,
  item,
}: {
  projectId: string;
  item: AttentionItem;
}) => ({ kind: "review", projectId, item }) as const;

const rowKinds: {
  [K in RowKind]: {
    label: string;
    copy: (subject: Subjects[K]) => [heading: string, reason: string];
    action: (subject: Subjects[K]) => SyncPanelAction | null;
  };
} = {
  review: {
    label: "Review",
    copy: ({ item, reason }) => [item.title, reason],
    action: review,
  },
  skillCopies: {
    label: "Review",
    copy: ({ item }) => [item.title, "Local copies need review"],
    action: review,
  },
  queuedUpload: {
    label: "Review",
    copy: ({ item }) => [item.title, "Upload held for review"],
    action: ({ uploadId }) => ({ kind: "reviewUpload", uploadId }),
  },
  request: {
    label: "Review",
    copy: ({ item, reason }) => [item.title, reason],
    action: ({ projectId }) => ({ kind: "requests", projectId }),
  },
  conflict: {
    label: "Resolve",
    copy: ({ item }) => [item.title, "Edited here and in the team copy"],
    action: ({ projectId, item }) => ({
      kind: "open",
      projectId,
      resourceId: item.conflicts[0].resourceId,
    }),
  },
  sharedVersionChanged: {
    label: "Review",
    copy: ({ item }) => [
      item.title,
      "Shared version changed since you queued it",
    ],
    action: ({ uploadId }) => ({ kind: "reviewUpload", uploadId }),
  },
  folder: {
    label: "Reconnect",
    copy: ({ heading, path }) => [
      heading,
      `${homeRelativePath(path)} can’t be found`,
    ],
    action: ({ projectId, sourceId, path }) => ({
      kind: "reconnect",
      projectId,
      sourceId,
      path,
    }),
  },
  uploadFailed: {
    label: "Retry project uploads",
    copy: ({ item, error }) => [item.title, `Upload failed · ${error}`],
    action: ({ projectId }) => ({ kind: "retryUploads", projectId }),
  },
  uploadRejected: {
    label: "View",
    copy: ({ item, error }) => [item.title, `Rejected by server · ${error}`],
    action: open,
  },
  tooLarge: {
    label: "Open",
    copy: ({ item }) => [item.title, "Over 128 MB, stays on this Mac"],
    action: open,
  },
  unsupported: {
    label: "Open",
    copy: ({ item }) => [
      item.title,
      item.kind === "session"
        ? "Unsupported transcript format"
        : "Unsupported format",
    ],
    action: open,
  },
  linkedFile: {
    label: "Open",
    copy: ({ item }) => [item.title, "Linked file, stays on this Mac"],
    action: open,
  },
  issue: {
    label: "Open",
    copy: ({ item, error }) => [item.title, error],
    action: open,
  },
  onlyMeSkill: {
    label: "",
    copy: ({ heading, error }) => [heading, error],
    action: () => null,
  },
  projectIssue: {
    label: "Retry",
    copy: ({ heading, error }) => [heading, error],
    action: ({ projectId }) => ({ kind: "rescanProject", projectId }),
  },
  unindexedFile: {
    label: "Copy path",
    copy: ({ heading, reason }) => [heading, reason],
    action: ({ path }) => (path ? { kind: "copyPath", path } : null),
  },
  setupError: {
    label: "Retry",
    copy: ({ name, error }) => [name, `Setup failed · ${error}`],
    action: () => ({ kind: "syncNow" }),
  },
  actionError: {
    label: "Dismiss",
    copy: ({ title, error }) => [title, error],
    action: () => ({ kind: "dismissError" }),
  },
  refreshError: {
    label: "Retry",
    copy: ({ error }) => ["Couldn’t refresh sync status", error],
    action: () => ({ kind: "refresh" }),
  },
};
const kindOrder = Object.keys(rowKinds) as RowKind[];

interface ListRow {
  key: string;
  heading: string;
  reason: string;
  decidedAt?: string;
}

export interface ActionRow extends ListRow {
  label: string;
  accessibleLabel?: string;
  action: SyncPanelAction | null;
}

export type PanelRow = ActionRow | (ListRow & { action: null });

export interface NeedsYouRow extends ActionRow {
  kind: RowKind;
}

export interface SessionRecoveryRow {
  key: string;
  kind: "sessionRecovery";
  projectId: string;
  episode: RecoveryEpisode;
}

const rowPriority = (kind: RowKind | "sessionRecovery") =>
  kindOrder.indexOf(kind === "sessionRecovery" ? "conflict" : kind);

function row<K extends RowKind>(
  key: string,
  kind: K,
  subject: Subjects[K],
): NeedsYouRow {
  const spec = rowKinds[kind];
  const [heading, reason] = spec.copy(subject);
  return {
    key,
    kind,
    heading,
    reason,
    label: spec.label,
    action: spec.action(subject),
  };
}

export interface NeedsYouGroup {
  projectId: string | null;
  label: string | null;
  rows: (NeedsYouRow | SessionRecoveryRow)[];
}

export interface UpNextRow {
  key: string;
  name: string;
  pill: string;
  tone: "amber" | "blue" | "neutral";
  title?: string;
  note?: string;
  cancel?: string;
}

export type ChipIndicator =
  | { kind: "dot"; tone: "green" | "amber" }
  | { kind: "icon"; icon: PanelIcon; tone: "default" | "muted" | "amber" };

export interface ChipState {
  label: string;
  name: string;
  indicator: ChipIndicator;
  count: number;
}

export type SyncTab = "needsYou" | "upNext" | "recent";

export interface SyncPanel {
  now: NowState;
  needsYou: NeedsYouGroup[];
  needsYouCount: number;
  upNext: UpNextRow[];
  recent: PanelRow[] | null;
  tabs: SyncTab[];
  defaultTab: SyncTab;
  chip: ChipState;
}

export interface SyncPanelInput {
  projectId?: string;
  state: Snapshot;
  queue: SyncQueueEntry[];
  now: number;
  actionError?: { title: string; error: string } | null;
  refreshError?: string;
  memberName: (id: string, projectId: string) => string;
}

const stale =
  "409: Resource changed; refresh and review the exact version again";

function itemRow(
  project: Project,
  item: AttentionItem,
  { memberName, state }: SyncPanelInput,
  retrying: boolean,
  missingFolders: NeedsYouRow[],
): NeedsYouRow | null {
  const projectId = project.id;
  const key = `${projectId}:${item.key}`;
  const subject = { projectId, item };
  if (item.conflicts.length) return row(key, "conflict", subject);
  if (
    item.kind === "skill" &&
    item.binding?.installationState !== "kept_local" &&
    (item.binding?.skillReviewFingerprint ||
      item.messages.some(isSkillConflictMessage))
  )
    return row(key, "skillCopies", subject);
  const held = item.uploads.find(
    (upload) =>
      (upload.kind === "plan" || upload.kind === "memory") && upload.reviewable,
  );
  if (held)
    return row(
      key,
      held.error === stale ? "sharedVersionChanged" : "queuedUpload",
      { ...subject, uploadId: held.id },
    );
  const [request] = item.requests;
  if (request)
    return row(key, "request", {
      ...subject,
      reason:
        request.author === state.user
          ? "Your request needs a decision"
          : `${memberName(request.author, projectId)} requested your review`,
    });
  if (item.binding || (item.draft && !isConsumer(project)))
    return row(key, "review", {
      ...subject,
      reason:
        item.kind === "session" && item.binding
          ? "Continued on another Mac"
          : item.binding?.installationState === "locally_modified"
            ? "Local edits kept, shared update waiting"
            : item.binding
              ? "Shared update ready"
              : "Local changes ready to share",
    });
  const scheduledRetry = (upload: Snapshot["outbox"][number]) =>
    retrying &&
    upload.error &&
    (upload.transientFailure ??
      (/^(408|429|5\d\d):/.test(upload.error) ||
        (state.sync?.online === false &&
          state.sync.reason === "offline" &&
          state.sync.error === upload.error)));
  const failed = item.uploads.find(
    (upload) => upload.error && !scheduledRetry(upload),
  );
  if (failed?.error) {
    if (isTerminalUploadError(failed.error))
      return row(key, "uploadRejected", {
        ...subject,
        error: writeError(failed.error),
      });
    return {
      ...row(key, "uploadFailed", { ...subject, error: failed.error }),
      accessibleLabel: `Retry project uploads for ${projectLabel(project)}`,
    };
  }

  const issues = item.errors.filter((issue) => {
    if (
      retrying &&
      item.uploads.some(
        (upload) => upload.error === issue.error && scheduledRetry(upload),
      )
    )
      return false;
    if (!missingFolders.length || !isFolderError(issue.error)) return true;
    const sourceId =
      scanTarget(projectId, issue.source)?.sourceId ?? item.sourceId;
    return !missingFolders.some(
      ({ action }) =>
        action?.kind === "reconnect" &&
        (!sourceId || action.sourceId === sourceId),
    );
  });
  const [onlyMe] = issues;
  if (
    !item.resourceId &&
    onlyMe &&
    isOnlyMeSkillIssue(projectId, onlyMe.source)
  )
    return row(key, "onlyMeSkill", {
      heading: item.title,
      error: onlyMe.error,
    });
  for (const issue of issues) {
    const reason = localOnlyReason(issue.error);
    if (!reason) continue;
    if (item.resourceId) return row(key, reason, subject);
    const target = scanTarget(projectId, issue.source)?.target;
    const path = target?.startsWith("plans:/")
      ? target.slice("plans:".length)
      : target;
    const heading = path ? homeRelativePath(path) : item.title;
    if (reason === "linkedFile")
      return row(key, "projectIssue", {
        projectId,
        heading,
        error: "Replace the symbolic link with a regular file, then retry.",
      });
    return row(key, "unindexedFile", {
      heading,
      reason:
        reason === "tooLarge"
          ? "Over 128 MB. Start a new session to sync future work."
          : "This file needs a supported format before it can sync.",
      path: path?.startsWith("/") ? path : undefined,
    });
  }
  const [issue] = issues;
  if (!issue) return null;
  if (item.resourceId)
    return row(key, "issue", { ...subject, error: issue.error });
  const target = scanTarget(projectId, issue.source)?.target;
  return row(key, "projectIssue", {
    projectId,
    heading: target ? homeRelativePath(target) : item.title,
    error: issue.error,
  });
}

function folderRows(project: Project): NeedsYouRow[] {
  const sources = (project.sources ?? []).filter((s) => !s.removedAt);
  const missing = project.sources
    ? sources.filter((s) => s.path && s.folderState === "reconnect")
    : project.path && project.folderState === "reconnect"
      ? [{ id: undefined, name: "", path: project.path }]
      : [];
  return missing.map((source) =>
    row(`${project.id}:folder:${source.id ?? ""}`, "folder", {
      projectId: project.id,
      heading: sources.length > 1 ? source.name : "Project folder",
      path: source.path!,
      sourceId: source.id,
    }),
  );
}

function setupRows(state: Snapshot): NeedsYouRow[] {
  const setup = state.onboarding?.setup;
  if (!setup || setup.step === "syncing" || setup.step === "retrying")
    return [];
  return setup.projects
    .filter((p) => setup.selected.includes(p.path) && p.status === "error")
    .map((p) =>
      row(`setup:${p.path}`, "setupError", {
        name: p.name,
        error: p.error || "Couldn’t sync",
      }),
    );
}

function resolveNow(
  { state, queue, now }: SyncPanelInput,
  projectName: (id: string) => string,
): NowState {
  const sync = state.sync;
  if (!state.user || (sync?.online === false && sync.reason === "signedOut"))
    return { kind: "signedOut" };
  if (!state.daemon?.running) return { kind: "syncOff" };
  const waiting = queue.filter((entry) => entry.state === "waiting");
  const nextRetry = Math.min(
    ...waiting.map((entry) => new Date(entry.notBefore ?? NaN).getTime()),
  );
  if (sync?.online === false && sync.reason !== "offline")
    return {
      kind: "accountError",
      error: sync.error || "Thencee couldn’t reach your account",
      nextTry: Number.isFinite(nextRetry) && nextRetry > now ? nextRetry : null,
    };
  if (sync?.online === false) return { kind: "offline" };
  const active = queue.find((entry) => entry.state === "running");
  const live = state.syncProgress ?? null;
  const progress = active && live?.projectId !== active.projectId ? null : live;
  const project = active?.projectId ?? progress?.projectId;
  const name = project ? projectName(project) : null;
  const item =
    progress?.detail && name && progress.detail.startsWith(`${name} · `)
      ? progress.detail.slice(name.length + 3)
      : progress?.detail === name
        ? null
        : (progress?.detail ?? null);
  if (active?.cancelRequested)
    return {
      kind: "stopping",
      projectName: projectName(active.projectId),
      item,
    };
  const total = progress?.total ?? 0;
  if (progress && total > 0 && progress.completed !== undefined)
    return {
      kind: "transfer",
      projectName: name,
      direction: progress.direction ?? null,
      label: progress.label,
      completed: Math.min(total, Math.max(0, progress.completed)),
      total,
      item,
      stop: active?.projectId ?? null,
    };
  if (active || progress)
    return {
      kind: "checking",
      label: progress?.label ?? "Preparing sync",
      projectName: name,
      detail:
        [name, item].filter(Boolean).join(" · ") ||
        count(queue.length || state.projects.length, "project", "projects"),
      stop: active?.projectId ?? null,
    };
  const queued = queue.filter((entry) => entry.state === "queued");
  if (queued.length) return { kind: "queued", count: queued.length };
  if (waiting.length) return { kind: "waiting", retryAt: nextRetry };
  if (queue.length) {
    const startsAt = Math.min(
      ...queue.map((entry) => new Date(entry.notBefore ?? NaN).getTime()),
    );
    return { kind: "scheduled", startsAt };
  }
  const pending = state.outbox.filter((upload) => !upload.error).length;
  if (pending) return { kind: "pending", count: pending };
  if (!sync) return { kind: "connecting" };
  if (!sync.lastSync) return { kind: "neverSynced" };
  return {
    kind: "upToDate",
    lastSync: sync.lastSync,
    projects: state.projects.length,
  };
}

interface ChipSpec {
  label: string;
  name?: string;
  indicator: ChipIndicator;
}
const chips: Record<NowState["kind"], ChipSpec> = {
  signedOut: {
    label: "Signed out",
    indicator: { kind: "icon", icon: "info", tone: "muted" },
  },
  syncOff: {
    label: "Sync off",
    indicator: { kind: "icon", icon: "sync", tone: "muted" },
  },
  accountError: {
    label: "Can’t connect",
    indicator: { kind: "icon", icon: "cloudOff", tone: "amber" },
  },
  offline: {
    label: "Offline",
    indicator: { kind: "icon", icon: "wifiOff", tone: "muted" },
  },
  stopping: {
    label: "Stopping…",
    indicator: { kind: "icon", icon: "pending", tone: "default" },
  },
  transfer: {
    label: "Syncing",
    indicator: { kind: "icon", icon: "pending", tone: "default" },
  },
  checking: {
    label: "Syncing",
    indicator: { kind: "icon", icon: "pending", tone: "default" },
  },
  queued: {
    label: "Queued",
    indicator: { kind: "icon", icon: "pending", tone: "muted" },
  },
  scheduled: {
    label: "First sync scheduled",
    indicator: { kind: "icon", icon: "clock", tone: "muted" },
  },
  waiting: {
    label: "Waiting to retry",
    indicator: { kind: "icon", icon: "clock", tone: "amber" },
  },
  pending: {
    label: "Pending",
    name: "Changes pending",
    indicator: { kind: "icon", icon: "pending", tone: "muted" },
  },
  connecting: {
    label: "Connecting",
    indicator: { kind: "icon", icon: "clock", tone: "muted" },
  },
  neverSynced: {
    label: "Connected",
    indicator: { kind: "dot", tone: "green" },
  },
  upToDate: { label: "Up to date", indicator: { kind: "dot", tone: "green" } },
};

function resolveChip(now: NowState, needsYou: number): ChipState {
  const idle = now.kind === "upToDate" || now.kind === "neverSynced";
  const chip: ChipSpec =
    idle && needsYou
      ? { label: "Needs you", indicator: { kind: "dot", tone: "amber" } }
      : chips[now.kind];
  const base = chip.name ?? chip.label;
  const items = count(needsYou, "item", "items");
  return {
    label: chip.label,
    indicator: chip.indicator,
    count: needsYou,
    name: !needsYou
      ? base
      : idle
        ? `${base}, ${items}`
        : `${base}, ${items} ${needsYou === 1 ? "needs" : "need"} you`,
  };
}

function projectRecovery(
  state: Pick<Snapshot, "user" | "resources" | "outbox">,
  projectId: string,
  items: AttentionItem[],
) {
  if (!items.some((item) => item.kind === "session" && item.conflicts.length))
    return { items, episodes: [] };

  const queued = new Map(
    state.outbox.flatMap((upload) =>
      !upload.error && upload.resourceId && upload.sessionResolution
        ? [[upload.resourceId, upload.sessionResolution] as const]
        : [],
    ),
  );
  let remaining = items;
  if (queued.size) {
    const deleted = new Map(
      state.resources
        .filter((r) => r.kind === "session" && r.deleted)
        .map((r) => [r.resourceId, r.revision]),
    );
    remaining = items.filter((item) => {
      const id = item.resourceId;
      const pending = id && queued.get(id);
      // A queued choice covers only the exact deleted revision and its own
      // conflict diagnostics. New requests, edits and errors stay actionable.
      return !(
        id &&
        pending &&
        deleted.get(id) === pending.revision &&
        item.conflicts.length === 1 &&
        item.conflicts[0].id === pending.conflictId &&
        item.conflicts[0].revision === pending.revision &&
        !item.binding &&
        !item.draft &&
        !item.requests.length &&
        !item.uploads.length &&
        item.errors.every(
          ({ source, error }) =>
            source === id &&
            (error ===
              "Session conflict: choose Keep, Override, or Create copy" ||
              error === "Local changes are queued; incoming version staged"),
        )
      );
    });
  }
  const episodes =
    remaining.filter((item) => item.kind === "session" && item.conflicts.length)
      .length >= 2
      ? recoveryEpisodes(state, remaining, projectId)
      : [];
  if (!episodes.length) return { items: remaining, episodes };
  const grouped = new Set(
    episodes.flatMap(({ sessions }) => sessions.map(({ id }) => id)),
  );
  return {
    items: remaining.filter(
      (item) => !item.resourceId || !grouped.has(item.resourceId),
    ),
    episodes,
  };
}

/** Keep catalog and recovery indexing outside the frequent progress updates. */
export function indexSyncPanelAttention(
  state: Parameters<typeof workspaceAttention>[0] & Pick<Snapshot, "user">,
) {
  return workspaceAttention(state).map(
    ({ project, items, resources, outbox, waitingRequests }) => ({
      project,
      waitingRequests,
      ...projectRecovery(
        { user: state.user, resources, outbox },
        project.id,
        items,
      ),
    }),
  );
}

type LiveRow = Pick<ActionRow, "label" | "accessibleLabel" | "action">;
const choiceKinds = new Set<RowKind>([
  "conflict",
  "skillCopies",
  "review",
  "uploadRejected",
]);

function recentRows(
  receipts: SyncReceipt[],
  {
    projectId,
    projects,
    live,
    title,
  }: {
    projectId?: string;
    projects: Map<string, Project>;
    live: Map<string, LiveRow>;
    title: ReturnType<typeof receiptTitles>;
  },
): PanelRow[] {
  return receipts.flatMap((receipt): PanelRow[] => {
    const project = projects.get(receipt.projectId);
    const status = receiptStatus(receipt);
    if (!project || !status) return [];
    const name = title(receipt);
    const elsewhere = project.id !== projectId;
    const key = `receipt:${receipt.id}`;
    const heading = elsewhere ? `${projectLabel(project)} · ${name}` : name;
    const { decidedAt } = receipt;
    const choice = awaitsChoice(receipt)
      ? live.get(`${project.id}:${receipt.resourceId}`)
      : undefined;
    if (!choice)
      return [{ key, heading, reason: status, decidedAt, action: null }];
    return [
      {
        key,
        heading,
        reason: needsChoice,
        decidedAt,
        label: choice.label,
        accessibleLabel:
          choice.accessibleLabel ??
          (elsewhere
            ? `${choice.label} ${name} in ${projectLabel(project)}`
            : `${choice.label} ${name}`),
        action: choice.action,
      },
    ];
  });
}

export function resolveSyncPanel(
  input: SyncPanelInput,
  indexedAttention?: ReturnType<typeof indexSyncPanelAttention>,
  receiptTitle?: ReturnType<typeof receiptTitles>,
): SyncPanel {
  const { state, queue, now } = input;
  const projects = new Map(state.projects.map((p) => [p.id, p]));
  const projectName = (id: string) => {
    const project = projects.get(id);
    return project ? projectLabel(project) : "Project";
  };
  const nowState = resolveNow(input, projectName);
  const signedOut = nowState.kind === "signedOut";
  const hideQueue = signedOut || nowState.kind === "syncOff";
  const attention = signedOut
    ? []
    : (indexedAttention ?? indexSyncPanelAttention(state));
  const retrying = new Set(
    queue
      .filter(
        (entry) =>
          !hideQueue && entry.state === "waiting" && !entry.cancelRequested,
      )
      .map((entry) => entry.projectId),
  );
  const live = new Map<string, LiveRow>();
  const projectGroups = attention.flatMap(({ project, items, episodes }) => {
    const folders = folderRows(project);
    for (const { sessions } of episodes)
      for (const { id } of sessions)
        live.set(`${project.id}:${id}`, {
          label: "View",
          action: { kind: "open", projectId: project.id, resourceId: id },
        });
    const rows = [
      ...episodes.map((episode): SessionRecoveryRow => ({
        kind: "sessionRecovery",
        key: `${project.id}:session-recovery:${episode.sessions[0].id}`,
        projectId: project.id,
        episode,
      })),
      ...items.flatMap((item) => {
        const row = itemRow(
          project,
          item,
          input,
          retrying.has(project.id),
          folders,
        );
        if (row && item.resourceId && choiceKinds.has(row.kind))
          live.set(`${project.id}:${item.resourceId}`, row);
        return row ?? [];
      }),
    ].sort((a, b) => rowPriority(a.kind) - rowPriority(b.kind));
    return folders.length || rows.length
      ? [
          {
            projectId: project.id,
            label: projectLabel(project),
            rows: [...folders, ...rows],
          },
        ]
      : [];
  });
  const workspace: NeedsYouRow[] = [];
  const actionError = input.actionError;
  if (
    state.user &&
    actionError &&
    !(nowState.kind === "accountError" && nowState.error === actionError.error)
  )
    workspace.push(row("action-error", "actionError", actionError));
  if (state.user && input.refreshError)
    workspace.push(
      row("refresh-error", "refreshError", { error: input.refreshError }),
    );
  if (!signedOut) workspace.push(...setupRows(state));
  const needsYou: NeedsYouGroup[] = [
    ...projectGroups.filter(({ rows }) => rows[0].kind === "folder"),
    ...(workspace.length
      ? [{ projectId: null, label: null, rows: workspace }]
      : []),
    ...projectGroups.filter(({ rows }) => rows[0].kind !== "folder"),
  ];
  const needsYouCount = needsYou.reduce((n, g) => n + g.rows.length, 0);

  const shown =
    nowState.kind === "stopping" ||
    nowState.kind === "transfer" ||
    nowState.kind === "checking";
  const held: UpNextRow[] = (state.onlyMeHeld ?? []).flatMap((skill) => {
    const project = projects.get(skill.projectId);
    return project
      ? [
          {
            key: `only-me:${project.id}:${skill.id}`,
            name:
              project.id === input.projectId
                ? skill.title
                : `${projectLabel(project)} · ${skill.title}`,
            pill: skill.installed ? "Earlier version" : "Not installed",
            tone: "neutral" as const,
            note: skill.installed
              ? "The new version of this Only me skill has scripts, so Thencee keeps the earlier version on this Mac."
              : "This Only me skill has scripts, so Thencee doesn’t install it on this Mac.",
          },
        ]
      : [];
  });
  const upNext: UpNextRow[] = hideQueue
    ? []
    : [
        ...queue
          .filter((entry) => !(shown && entry.state === "running"))
          .map((entry) => ({
            key: `queue:${entry.projectId}`,
            name: projectName(entry.projectId),
            pill: entry.cancelRequested
              ? "Stopping…"
              : nowState.kind === "offline"
                ? "Offline"
                : queueStateLabel(entry, now),
            tone:
              entry.cancelRequested || nowState.kind === "offline"
                ? ("neutral" as const)
                : entry.state === "waiting"
                  ? ("amber" as const)
                  : entry.state === "scheduled"
                    ? ("blue" as const)
                    : ("neutral" as const),
            title: queueScheduleTitle(entry),
            cancel: entry.cancelRequested ? undefined : entry.projectId,
          })),
        ...attention.flatMap(({ project, waitingRequests }) =>
          waitingRequests.map((request) => ({
            key: `request:${project.id}:${request.id}`,
            name:
              project.id === input.projectId
                ? request.title
                : `${projectLabel(project)} · ${request.title}`,
            pill: "Waiting on team",
            tone: "neutral" as const,
          })),
        ),
        ...held,
      ];

  const receipts = signedOut ? null : state.receipts;
  const recent = receipts
    ? recentRows(receipts, {
        projectId: input.projectId,
        projects,
        live,
        title: receiptTitle ?? receiptTitles(receipts, state),
      })
    : null;
  const lists: SyncTab[] = hideQueue ? ["needsYou"] : ["needsYou", "upNext"];
  if (recent) lists.push("recent");
  const tabs = needsYouCount || upNext.length || recent?.length ? lists : [];
  return {
    now: nowState,
    needsYou,
    needsYouCount,
    upNext,
    recent,
    tabs,
    defaultTab: needsYouCount
      ? "needsYou"
      : upNext.length > held.length
        ? "upNext"
        : recent?.length
          ? "recent"
          : "needsYou",
    chip: resolveChip(nowState, needsYouCount),
  };
}
