import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "../platform/product-command.js";
import { WorkspaceCache } from "../platform/workspace-cache.js";
import type {
  ProjectSharing,
  Snapshot,
  SyncProgress,
  SyncQueueEntry,
} from "../../types.js";
import type { ActionFeedback } from "../library/use-resource-actions.js";
import { queueEntries } from "../sync/sync-queue.js";

const empty: Snapshot = {
  user: null,
  config: null,
  projects: [],
  resources: [],
  bindings: [],
  conflicts: [],
  activity: [],
  outbox: [],
  errors: [],
  sync: null,
  daemon: null,
  devices: [],
  deviceId: "",
  background: null,
};

const reasonOf = (error: unknown) =>
  error instanceof Error ? error.message : String(error);

export function useWorkspace() {
  const [state, setState] = useState(empty);
  const [queue, setQueue] = useState<{
    scope: string;
    entries: SyncQueueEntry[];
  } | null>(null);
  const queueGeneration = useRef(0);
  const [hasSnapshot, setHasSnapshot] = useState(false);
  const [project, setProjectId] = useState("");
  const projectSelectionEpoch = useRef(0);
  const projectSelectionSequence = useRef(0);
  const [error, setError] = useState("");
  const [refreshError, setRefreshError] = useState("");
  const [errorFeedback, setErrorFeedback] = useState<
    (ActionFeedback & { retry?: () => Promise<unknown> }) | null
  >(null);
  const [actionNotice, setActionNotice] = useState<{
    title: string;
    kind?: "success" | "queued";
  } | null>(null);
  const reportError = useCallback((message: string) => {
    setErrorFeedback(null);
    setError(message);
  }, []);
  const [busy, setBusy] = useState(false);
  const active = useRef(true);
  const generation = useRef(0);
  const pendingSnapshot = useRef(0);
  const locked = useRef(false);
  const workspaceScope = WorkspaceCache.scope(state);
  const snapshotScope = useRef(WorkspaceCache.scope(empty));
  const profile = state.profile;
  const user = state.user;
  const apiUrl = state.config?.apiUrl;
  const scope = JSON.stringify([
    state.profile,
    state.user,
    state.config?.apiUrl,
    project,
  ]);
  const scopeRef = useRef(scope);
  scopeRef.current = scope;
  useEffect(() => {
    setError("");
    setErrorFeedback(null);
    setActionNotice(null);
  }, [scope]);

  const setProject = useCallback(
    (id: string) => {
      if (!active.current || workspaceScope !== snapshotScope.current) return;
      setProjectId(id);
      if (user && apiUrl && id) {
        void invoke("remember_project", {
          projectId: id,
          accountId: user,
          serviceOrigin: apiUrl,
          selectionOrder: [
            projectSelectionEpoch.current,
            ++projectSelectionSequence.current,
          ],
        }).catch((error) => {
          console.warn("Could not save the selected project", error);
        });
      }
    },
    [workspaceScope, user, apiUrl],
  );

  const refreshSnapshot = useCallback(async () => {
    const current = ++generation.current;
    pendingSnapshot.current = current;
    try {
      const next = await invoke<Snapshot>("snapshot");
      if (!active.current || current !== generation.current) return;
      const nextScope = WorkspaceCache.scope(next);
      const restoringProject = nextScope !== snapshotScope.current;
      snapshotScope.current = nextScope;
      projectSelectionEpoch.current = next.projectSelectionEpoch ?? 0;
      setState(next);
      setHasSnapshot(true);
      setRefreshError("");
      setProjectId((selected) => {
        const id = (restoringProject ? next.lastProjectId : selected) ?? "";
        return next.projects.some((item) => item.id === id) ||
          next.inactive?.some((item) => item.id === id)
          ? id
          : (next.projects[0]?.id ?? "");
      });
      return next;
    } catch (error) {
      if (active.current && current === generation.current) {
        setRefreshError(reasonOf(error));
        throw error;
      }
    } finally {
      if (pendingSnapshot.current === current) pendingSnapshot.current = 0;
    }
  }, []);

  const refresh = useCallback(async () => {
    await refreshSnapshot();
  }, [refreshSnapshot]);

  const run = useCallback(
    async (
      action: () => Promise<unknown>,
      propagateError = true,
      feedback?: ActionFeedback,
    ) => {
      if (locked.current || !active.current) {
        if (propagateError)
          throw new Error(
            "Another operation is in progress. Try again shortly.",
          );
        return;
      }
      locked.current = true;
      const actionScope = scopeRef.current;
      generation.current += 1;
      setBusy(true);
      setError("");
      setErrorFeedback(null);
      try {
        await action();
        await refresh();
        if (
          feedback?.successTitle &&
          active.current &&
          actionScope === scopeRef.current
        )
          setActionNotice({
            title: feedback.successTitle,
            kind: feedback.kind,
          });
      } catch (error) {
        if (propagateError) {
          await refresh().catch(() => {});
          throw error;
        }
        if (active.current && actionScope === scopeRef.current) {
          setErrorFeedback({
            ...feedback,
            retry: feedback?.retryable ? action : undefined,
          });
          setError(String(error));
        }
      } finally {
        locked.current = false;
        if (active.current) setBusy(false);
      }
    },
    [refresh],
  );

  const act = useCallback(
    (action: () => Promise<unknown>, feedback?: ActionFeedback) =>
      run(action, false, feedback),
    [run],
  );

  useEffect(() => {
    active.current = true;
    let stopped = false;
    let timer: number | undefined;
    const poll = async () => {
      try {
        if (!locked.current && !pendingSnapshot.current) await refresh();
      } catch (error) {
        if (!stopped) setRefreshError(reasonOf(error));
      } finally {
        if (!stopped) timer = window.setTimeout(() => void poll(), 3000);
      }
    };
    void poll();
    return () => {
      stopped = true;
      active.current = false;
      generation.current += 1;
      window.clearTimeout(timer);
    };
  }, [refresh]);

  const running = state.daemon?.running;
  const queueScope = JSON.stringify([profile, user, apiUrl, running]);
  const queueScopeRef = useRef(queueScope);
  queueScopeRef.current = queueScope;
  const refreshQueue = useCallback(async () => {
    if (
      !active.current ||
      !user ||
      !running ||
      queueScopeRef.current !== queueScope
    )
      return;
    const current = ++queueGeneration.current;
    try {
      const next = queueEntries(await invoke("sync_queue_state"));
      if (
        !active.current ||
        current !== queueGeneration.current ||
        queueScopeRef.current !== queueScope
      )
        return;
      setQueue((previous) =>
        previous?.scope === queueScope &&
        JSON.stringify(previous.entries) === JSON.stringify(next)
          ? previous
          : { scope: queueScope, entries: next },
      );
    } catch {
      // The queue panel is descriptive; sync progress still drives the status.
    }
  }, [queueScope, user, running]);
  useEffect(() => {
    if (!user || !running) return;
    let stopped = false;
    let timer: number | undefined;
    const poll = async () => {
      try {
        const result = await invoke<{
          user: string | null;
          progress: SyncProgress | null;
        }>("sync_progress");
        if (!stopped && result.user === user && result.progress !== undefined)
          setState((current) =>
            current.profile === profile &&
            current.user === user &&
            current.config?.apiUrl === apiUrl &&
            JSON.stringify(current.syncProgress ?? null) !==
              JSON.stringify(result.progress)
              ? { ...current, syncProgress: result.progress }
              : current,
          );
      } catch {
        // The full snapshot poll still refreshes state and reports read errors.
      }
      if (!document.hidden && !stopped) await refreshQueue();
      if (!stopped) timer = window.setTimeout(() => void poll(), 500);
    };
    void poll();
    return () => {
      stopped = true;
      queueGeneration.current += 1;
      window.clearTimeout(timer);
      setQueue(null);
    };
  }, [profile, user, apiUrl, running, refreshQueue]);

  const acknowledgeProjectSharing = useCallback(
    (projectId: string, sharing: ProjectSharing) => {
      setState((current) =>
        current.profile === profile &&
        current.user === user &&
        current.config?.apiUrl === apiUrl &&
        current.projects.some((item) => item.id === projectId)
          ? {
              ...current,
              projects: current.projects.map((item) =>
                item.id === projectId ? { ...item, sharing } : item,
              ),
            }
          : current,
      );
    },
    [profile, user, apiUrl],
  );

  return {
    state,
    queue: queue?.scope === queueScope ? queue.entries : [],
    refreshQueue,
    hasSnapshot,
    project,
    setProject,
    error,
    setError: reportError,
    refreshError,
    errorFeedback,
    actionNotice,
    busy,
    act,
    run,
    refresh,
    refreshSnapshot,
    acknowledgeProjectSharing,
  };
}
