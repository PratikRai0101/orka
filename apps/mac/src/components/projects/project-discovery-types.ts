export type DiscoverySource = "claude" | "codex" | "pi";

export interface DiscoveredProject {
  path: string;
  displayPath: string;
  name: string;
  repository?: string;
  sources: DiscoverySource[];
  readable?: boolean;
  alreadyConnected?: boolean;
  connectedProjectId?: string;
  connectedProjectName?: string;
  lastActiveAt?: number;
  sessions?: number;
  sessionsPartial?: boolean;
  // Drafts saved before 0.3.16 have no relevance, so ranking falls back to recency.
  relevance?: number;
  worktrees?: number;
  worktreePaths?: string[];
  linkedWorktreePaths?: string[];
  // Set on rows that came from a folder pick, so a rescan checks them again.
  folderPick?: boolean;
  pendingChanges?: number;
  weakSignal?: boolean;
  registered?: boolean;
  isGit?: boolean;
  matchHint?: "remote" | "name";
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

export interface DiscoveryResult {
  projects: DiscoveredProject[];
  tools?: Partial<Record<DiscoverySource, boolean>>;
  truncated?: boolean;
  incomplete?: boolean;
}
