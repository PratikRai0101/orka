import type {
  Resource,
  SessionConflict,
  Activity,
  RepositoryBinding,
} from "@portable/protocol";
import type {
  ReviewRequest,
  EffectiveAccess,
  RolePolicies,
} from "@portable/protocol";
/** Agents whose sessions Orka shares as snapshots, selected or automatic. */
export type SnapshotSource = "pi" | "opencode" | "antigravity";
export type ResourceSource = Resource["source"] | SnapshotSource;
export type WorkspaceResource =
  | Resource
  | (Omit<Resource, "source" | "kind"> & {
      source: SnapshotSource;
      kind: "session" | "plan";
    });
export type ProjectResource = WorkspaceResource & {
  repositoryName?: string;
  repositorySourceId?: string;
  local?: true;
  localChanges?: boolean;
  /** A native transcript that can be read here and exceeds the sharing limit. */
  oversizedLocalSession?: { sizeBytes: number };
  sharedRevision?: number;
  global?: boolean;
  sharing?: "queued" | "approval" | "paused" | "blocked";
  onlyMe?: true;
  fork?: {
    parentId: string;
    nativeId: string | null;
    destination: "desktop" | "terminal" | "warp" | "iterm2";
    createdAt: string;
  };
  localForkId?: string;
  nativeForkParentId?: string;
};
export type ProjectPage = "home" | "members" | "reviews" | Resource["kind"];
export type ProjectSharing = Record<Resource["kind"], boolean>;
// Adapted from the knowledge roles API contract; the next protocol vendor update replaces this type.
export type KnowledgeRole = "contributor" | "consumer";
export interface ProjectMember {
  id: string;
  role: string;
  name?: string;
  displayName?: string | null;
  email?: string | null;
  avatarUrl?: string | null;
  avatarData?: string | null;
  // Adapted from the knowledge roles API contract; the next protocol vendor update replaces this field.
  knowledgeRole?: KnowledgeRole | null;
  // Adapted from the remote-mismatch admin visibility contract; populated when orka-api reports member mismatches.
  remoteMismatches?: {
    sourceId: string;
    sourceName?: string | null;
    checkoutRemote?: string | null;
  }[];
}
export interface Project {
  id: string;
  name: string;
  localName?: string | null;
  path?: string | null;
  sources?: {
    id: string;
    name: string;
    removedAt?: string | null;
    mergedIntoSourceId?: string | null;
    path?: string | null;
    folderState?: "connected" | "reconnect" | "locate" | "repository-conflict";
    remoteKey?: string;
    queuedChanges?: number;
    gitRepository?: boolean;
    remoteMismatch?: boolean;
    checkoutRemote?: string | null;
    syncStartsAt?: string | null;
    repository?: RepositoryBinding | null;
    repositoryRevision?: number;
  }[];
  folderState?: "connected" | "reconnect" | "locate";
  role: "owner" | "admin" | "member";
  sharing?: ProjectSharing | null;
  governed?: boolean;
  privateSaving?: boolean;
  rolePolicies?: RolePolicies | null;
  // Adapted from the knowledge roles API contract; the next protocol vendor update replaces these fields.
  knowledgeRoles?: boolean;
  knowledgeRole?: KnowledgeRole | null;
  policyRevision?: number;
  lifecycleRevision?: number;
  archivedAt?: string | null;
  deletedAt?: string | null;
  purgeAfter?: string | null;
  heldChanges?: number;
  pendingChanges?: number;
  pendingEnvPublications?: number;
  purged?: boolean | null;
  revoked?: boolean | null;
  detachedAt?: string | null;
  hidden?: boolean | null;
}
export interface Binding {
  resourceId?: string;
  projectId?: string;
  base?: WorkspaceResource;
  nativeId?: string;
  paths?: string[];
  needsCopy?: boolean;
  installationState?: string;
  availableRevision?: number;
  skillReviewFingerprint?: string | null;
  heldSkillEvidence?: { score: 0 | 1; reason: string };
}
export type ServiceMode = "cloud" | "self-hosted";
export interface SyncProgress {
  projectId?: string;
  label: string;
  detail?: string | null;
  completed?: number;
  total?: number | null;
  direction?: "upload" | "download";
}
export interface SyncQueueEntry {
  projectId: string;
  state: "queued" | "running" | "waiting" | "scheduled";
  reason: string;
  attempts: number;
  notBefore: string | null;
  cancelRequested?: boolean;
}
export interface HeldOnlyMeSkill {
  projectId: string;
  id: string;
  title: string;
  installed: boolean;
}
export interface SyncReceipt {
  id: string;
  projectId: string;
  resourceId: string;
  kind: "memory" | "instructions" | "plan" | "skill" | "session";
  outcome: "kept" | "merged" | "held" | "dropped" | "rejected";
  reason: string | null;
  decidedAt: string;
}
export interface Snapshot {
  sessionFilesNoticePending?: boolean;
  syncMinutesMigrated?: boolean;
  onboarding?: import("./components/onboarding/model.js").OnboardingInfo;
  accountProfile?:
    import("./components/onboarding/model.js").AccountProfile | null;
  localSkills?: ProjectResource[];
  privateItems?: string[];
  onlyMeHeld?: HeldOnlyMeSkill[];
  drafts?: LocalDraft[];
  reviewRequests?: (ReviewRequest & {
    evidenceScore?: 0 | 1 | 2;
    evidenceReason?: string;
  })[];
  governance?: {
    projectId: string;
    catalog: {
      access: Record<string, EffectiveAccess>;
      members?: ProjectMember[];
    };
  }[];
  profile?: string;
  platform?: string;
  user: string | null;
  config: {
    apiUrl: string;
    syncMinutes: number;
    syncMinutesChosen?: boolean;
    mode?: ServiceMode;
    cloudUrl?: string;
    selfHostedUrl?: string;
  } | null;
  projects: Project[];
  lastProjectId?: string | null;
  projectSelectionEpoch?: number;
  inactive?: Project[];
  deletedProjects?: Project[];
  archivedProjects?: Project[];
  managedProjects?: Project[];
  resources: ProjectResource[];
  bindings: Binding[];
  conflicts: SessionConflict[];
  activity: Activity[];
  outbox: {
    id: string;
    project: string;
    error: string | null;
    resourceId?: string | null;
    title?: string | null;
    kind?: Resource["kind"] | null;
    reviewable?: boolean;
    waitingForOwner?: boolean;
    sessionResolution?: { conflictId: string; revision: number } | null;
    /** Native identified a temporary upload failure eligible for automatic retry. */
    transientFailure?: boolean;
  }[];
  receipts?: SyncReceipt[] | null;
  errors: { source: string; error: string }[];
  sync: {
    online: boolean;
    lastSync?: string;
    error?: string;
    reason?: "offline" | "signedOut" | "service";
  } | null;
  syncProgress?: SyncProgress | null;
  daemon: { running: boolean; heartbeat?: string; error?: string } | null;
  devices:
    | {
        id: string;
        name: string;
        seen_at: string;
        hardwareFamily?: string | null;
      }[]
    | null;
  deviceId: string;
  localHardwareFamily?: string | null;
  background: boolean | null;
  memoryNewestEditWins?: boolean;
}
export interface LocalDraft {
  id: string;
  projectId: string;
  resource: WorkspaceResource;
  status: string;
  automaticSharing?: boolean;
  createdAt: string;
  updatedAt?: string;
  request?: ReviewRequest;
  requestId?: string;
  submission?: { id?: string; resource?: Pick<Resource, "resourceId"> };
  dismissalReason?: string;
  archivedAt?: string;
}
export interface SessionSnapshotDownload {
  conflictId?: string | null;
  snapshotHash: string;
}
export type SessionSnapshotSelection =
  | SessionSnapshotDownload
  | {
      conflictId?: string;
      reviewed: Pick<
        WorkspaceResource,
        "projectId" | "resourceId" | "source"
      > & {
        files: Pick<Resource["files"][number], "path" | "hash">[];
      };
    };

export type LocalHandoffSelection = {
  localContentRevision: string;
  conversationHash?: string;
  conflictId?: never;
};

export type HandoffSessionSelection =
  | (SessionSnapshotSelection & { localContentRevision?: never })
  | LocalHandoffSelection;

export interface SessionTranscriptOpen {
  readerId: string;
  sessionSnapshot: SessionSnapshotDownload | null;
  localContentRevision?: string;
  removed?: boolean;
}

export interface SessionTranscriptRange {
  offset: number;
  text: string;
  nextOffset: number;
  eof: boolean;
}

export type Inspection = {
  conversation?: string | null;
  content: string | null;
  previous: string | null;
  paths: string[] | null;
} & (
  | { tooLarge?: false }
  | {
      tooLarge: true;
      content: null;
      size: number;
      sessionSnapshot: SessionSnapshotSelection;
    }
);
export interface SessionMessage {
  index: number;
  role: "user" | "assistant";
  text: string;
}
export interface SessionPage {
  sessionSnapshot?: SessionSnapshotDownload;
  messages: SessionMessage[];
  total: number;
  offset: number;
  removed?: boolean;
}
