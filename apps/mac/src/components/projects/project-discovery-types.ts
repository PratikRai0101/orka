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
  relevance?: number;
  worktrees?: number;
  worktreePaths?: string[];
  linkedWorktreePaths?: string[];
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
