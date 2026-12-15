import { open } from "@tauri-apps/plugin-dialog";
import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "../platform/product-command.js";
import type { FolderCandidate } from "./source-folders.js";
import type {
  DiscoveredProject,
  DiscoveryResult,
} from "./project-discovery-types.js";

const DAY_MS = 86_400_000;
const RECENT_WINDOW_DAYS = 30;
const RECENT_LIMIT = 8;

export function folderDisplayName(path: string) {
  const parts = path.split("/");
  for (let index = parts.length - 1; index >= 0; index -= 1) {
    const part = parts[index];
    if (part) return part;
  }
  return path;
}

export function isRecentCandidate(project: DiscoveredProject, now: number) {
  if (project.folderPick || project.matchHint) return true;
  if (project.weakSignal) return false;
  if (!project.lastActiveAt || project.lastActiveAt <= 0) return false;
  return now - project.lastActiveAt <= RECENT_WINDOW_DAYS * DAY_MS;
}

export function partitionDiscoveredProjects(
  projects: readonly DiscoveredProject[],
  query: string,
  showAll: boolean,
  now = Date.now(),
) {
  const trimmed = query.trim().toLowerCase();
  if (trimmed) {
    const matched = projects.filter((project) =>
      [
        project.name,
        project.repository,
        project.path,
        project.displayPath,
        project.connectedProjectName,
      ].some((value) => value?.toLowerCase().includes(trimmed)),
    );
    return {
      visible: matched,
      recentCount: matched.length,
      totalCount: projects.length,
      hiddenCount: 0,
      searching: true,
    };
  }

  const directPicks = projects.filter((project) => project.folderPick);
  const recentPool = projects.filter(
    (project) => !project.folderPick && isRecentCandidate(project, now),
  );
  const recent =
    directPicks.length || recentPool.length
      ? [...directPicks, ...recentPool.slice(0, RECENT_LIMIT)]
      : projects
          .filter((project) => !project.weakSignal)
          .slice(0, RECENT_LIMIT);
  const effectiveRecent =
    recent.length > 0 ? recent : projects.slice(0, RECENT_LIMIT);

  if (showAll) {
    return {
      visible: [...projects],
      recentCount: effectiveRecent.length,
      totalCount: projects.length,
      hiddenCount: 0,
      searching: false,
    };
  }

  return {
    visible: effectiveRecent,
    recentCount: effectiveRecent.length,
    totalCount: projects.length,
    hiddenCount: Math.max(0, projects.length - effectiveRecent.length),
    searching: false,
  };
}

export function formatRelativeActivity(
  timestamp: number | undefined,
  now = Date.now(),
) {
  if (!timestamp || timestamp <= 0) return "";
  const diffMs = Math.max(0, now - timestamp);
  const minutes = Math.floor(diffMs / 60_000);
  if (minutes < 1) return "Just now";
  if (minutes < 60) return `${minutes}m ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours}h ago`;
  const days = Math.floor(hours / 24);
  if (days === 1) return "Yesterday";
  if (days < 30) return `${days}d ago`;
  const months = Math.floor(days / 30);
  if (months < 12) return `${months}mo ago`;
  const years = Math.floor(days / 365);
  return `${years}y ago`;
}

export function useProjectDiscovery({
  enabled = true,
  projectId,
  sourceId,
  folderCandidates = [],
  allowConnectedPath,
}: {
  enabled?: boolean;
  projectId?: string;
  sourceId?: string;
  folderCandidates?: readonly FolderCandidate[];
  allowConnectedPath?: string;
} = {}) {
  const [projects, setProjects] = useState<DiscoveredProject[]>([]);
  const latestProjects = useRef<DiscoveredProject[]>([]);
  const [manualPicks, setManualPicks] = useState<DiscoveredProject[]>([]);
  const [loading, setLoading] = useState(false);
  const [error, setError] = useState("");
  const [incomplete, setIncomplete] = useState(false);
  const request = useRef(0);

  const load = useCallback(
    async (force = false) => {
      const id = ++request.current;
      setLoading(true);
      setError("");
      try {
        const result = await invoke<DiscoveryResult>("discover_projects", {
          force,
          projectId: projectId ?? null,
          sourceId: sourceId ?? null,
        });
        if (request.current !== id) return;
        latestProjects.current = result?.projects ?? [];
        setProjects(latestProjects.current);
        setIncomplete(Boolean(result?.incomplete || result?.truncated));
      } catch (caught) {
        if (request.current === id) {
          setError(String(caught).replace(/^Error:\s*/, ""));
        }
      } finally {
        if (request.current === id) setLoading(false);
      }
    },
    [projectId, sourceId],
  );

  useEffect(() => {
    if (!enabled) return;
    void load(false);
    return () => {
      request.current += 1;
    };
  }, [enabled, load]);

  const browseFolders = useCallback(
    async (multiple = true, defaultPath?: string) => {
      const picked = await open({
        directory: true,
        multiple,
        title: multiple ? "Browse folders" : "Choose a folder",
        defaultPath,
      });
      const paths = typeof picked === "string" ? [picked] : (picked ?? []);
      if (!paths.length) return [];
      const available = paths.filter(
        (path) =>
          path === allowConnectedPath ||
          !latestProjects.current.some(
            (project) => project.path === path && project.alreadyConnected,
          ),
      );
      if (!available.length) {
        throw new Error("Choose a folder that is not already connected.");
      }
      setManualPicks((previous) => {
        const next = new Map(previous.map((item) => [item.path, item]));
        for (const path of available) {
          if (!next.has(path)) {
            next.set(path, {
              path,
              displayPath: path,
              name: folderDisplayName(path),
              sources: [],
              readable: true,
              folderPick: true,
            });
          }
        }
        return [...next.values()];
      });
      return available;
    },
    [allowConnectedPath],
  );

  const merged = (() => {
    const byPath = new Map<string, DiscoveredProject>();
    for (const { name, path } of folderCandidates) {
      byPath.set(path, {
        name,
        path,
        displayPath: path,
        sources: [],
        folderPick: true,
      });
    }
    for (const pick of manualPicks) {
      byPath.set(pick.path, pick);
    }
    for (const item of projects) {
      const existing = byPath.get(item.path);
      byPath.set(item.path, existing ? { ...item, folderPick: true } : item);
    }
    return [...byPath.values()];
  })();

  return {
    projects: merged,
    loading,
    error,
    incomplete,
    refresh: () => load(true),
    browseFolders,
  };
}
