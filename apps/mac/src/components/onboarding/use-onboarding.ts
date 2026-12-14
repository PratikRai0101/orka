import { productAction } from "../platform/desktop-usage.js";
import { useCallback, useEffect, useRef, useState } from "react";
import { Channel } from "@tauri-apps/api/core";
import { invoke } from "../platform/product-command.js";
import { open } from "@tauri-apps/plugin-dialog";
import type { Snapshot } from "../../types.js";
import { defaultSharing } from "../projects/project-sharing.js";
import {
  destinationCandidates,
  initialDraft,
  rankedProjects,
  readableSelection,
  type AccountProfile,
  type DiscoveredProject,
  type OnboardingDraft,
  type OnboardingStep,
  type PendingInvite,
  defaultShare,
  shareFor,
  sharingPaths,
  suggestedSource,
  type ShareChoice,
  type OnboardingPlace,
  type ShareKind,
} from "./model.js";
export const onboardingCommand = <T>(
  action: string,
  input: unknown = {},
  context?: { user: string | null; service?: string },
  onConnectionConfirmed?: Channel<boolean>,
) =>
  invoke<T>("onboarding_command", {
    action,
    input,
    context: context ?? null,
    ...(onConnectionConfirmed && { onConnectionConfirmed }),
  });

interface DiscoveryResult {
  projects: DiscoveredProject[];
  truncated?: boolean;
  incomplete?: boolean;
}

function pickedRows(draft: OnboardingDraft) {
  const { folder } = draft;
  const prefix = folder.endsWith("/") ? folder : `${folder}/`;
  return draft.projects.filter(
    (row) =>
      row.folderPick ??
      (!!folder &&
        (row.path === folder ||
          row.path.startsWith(prefix) ||
          row.sources.length === 0)),
  );
}

function discoveryStep(projects: DiscoveredProject[]): OnboardingStep {
  if (!projects.length) return "empty";
  return projects.some((project) => project.readable === false)
    ? "partial-access"
    : "select";
}

function restoredDiscoveryStep(
  before: OnboardingDraft,
  projects: DiscoveredProject[],
): OnboardingStep {
  const step = discoveryStep(projects);
  if (before.step !== "select" || step !== "partial-access") return step;

  const knownBlocked = new Set(
    before.projects
      .filter((row) => row.readable === false)
      .map((row) => row.path),
  );
  return projects.some(
    (row) => row.readable === false && !knownBlocked.has(row.path),
  )
    ? "partial-access"
    : "select";
}

function foldedProject(history: DiscoveryResult, path: string) {
  if (history.incomplete || history.truncated) return;
  const matches = history.projects.filter((row) =>
    row.worktreePaths?.includes(path),
  );
  return matches.length === 1 ? matches[0] : undefined;
}

function reconcile(
  before: OnboardingDraft,
  projects: DiscoveredProject[],
  history: DiscoveryResult,
  extra: string[] = [],
) {
  const listed = new Map(projects.map((row) => [row.path, row]));
  const keep = new Set(extra);
  for (const path of before.selected) {
    if (listed.has(path)) {
      keep.add(path);
      continue;
    }
    const folded = foldedProject(history, path);
    const target = folded && listed.get(folded.path);
    if (target && target.readable !== false) keep.add(target.path);
  }
  const rows = rankedProjects(projects);
  return {
    projects: rows,
    selected: rows.filter((row) => keep.has(row.path)).map((row) => row.path),
  };
}

export function useOnboarding(
  state: Snapshot,
  refresh: () => Promise<void>,
  onComplete: (projectId: string) => void,
) {
  const scope = useRef({ user: state.user, service: state.config?.apiUrl });
  const command = useCallback(
    <T>(
      action: string,
      input: unknown = {},
      onConnectionConfirmed?: Channel<boolean>,
    ) =>
      onboardingCommand<T>(action, input, scope.current, onConnectionConfirmed),
    [],
  );
  const [draft, setDraft] = useState<OnboardingDraft>(() => {
    const saved = state.onboarding?.draft;
    const step =
      state.onboarding?.location?.ok === false
        ? "location"
        : saved?.step === "scanning"
          ? "discover"
          : ["finish-setup", "claude", "codex"].includes(saved?.step ?? "")
            ? "invite"
            : (saved?.step ?? "profile");
    return { ...initialDraft, ...saved, step };
  });
  const [profile, setProfile] = useState<AccountProfile | null>(
    state.accountProfile ?? null,
  );
  const [profileReady, setProfileReady] = useState(false);
  const [invites, setInvites] = useState<PendingInvite[] | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const current = useRef(draft);
  const applyDraft = useCallback((next: OnboardingDraft) => {
    current.current = next;
    setDraft(next);
  }, []);
  const active = useRef(true);
  const locked = useRef(false);
  const draftWrites = useRef(Promise.resolve());
  const draftDirty = useRef(false);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const checkpoint = useCallback(
    async (patch: Partial<OnboardingDraft>) => {
      if (!active.current)
        throw new Error("Account or service changed. Reopen onboarding.");
      const next = { ...current.current, ...patch };
      await command("checkpoint", next);
      if (active.current) applyDraft(next);
      return next;
    },
    [applyDraft, command],
  );
  const queueDraft = useCallback(
    (next: OnboardingDraft, reportError: boolean) => {
      applyDraft(next);
      draftDirty.current = true;
      draftWrites.current = draftWrites.current.then(async () => {
        if (!active.current) return;
        try {
          await command("checkpoint", next);
          if (current.current === next) draftDirty.current = false;
        } catch (e) {
          if (reportError && active.current && current.current === next)
            setError(String(e).replace(/^Error:\s*/, ""));
        }
      });
    },
    [applyDraft, command],
  );
  const adjustWrites = useRef(Promise.resolve());
  const adjust = (
    change: Partial<
      Pick<
        OnboardingDraft,
        "at" | "share" | "shareEach" | "perProject" | "agentsSkipped"
      >
    >,
  ) => {
    if (!active.current) return;
    setError("");
    applyDraft({ ...current.current, ...change });
    adjustWrites.current = adjustWrites.current
      .then(() => command("adjust", change))
      .then(
        () => {},
        (e) => {
          if (active.current) setError(String(e));
        },
      );
  };
  const applyJob = useCallback(
    (saved: OnboardingDraft) => {
      const known = current.current;
      const { at, share, shareEach, perProject } = known;
      applyDraft(
        at ? { ...known, ...saved, at, share, shareEach, perProject } : saved,
      );
    },
    [applyDraft],
  );
  const updateChoices = (
    patch: (
      draft: OnboardingDraft,
    ) => Partial<
      Pick<
        OnboardingDraft,
        | "selected"
        | "sharing"
        | "choices"
        | "sourceChoices"
        | "share"
        | "shareEach"
        | "perProject"
      >
    >,
  ) => {
    if (!active.current) return;
    if (current.current.at) {
      const { share, shareEach, perProject } = patch(current.current);
      adjust({
        ...(share && { share }),
        ...(shareEach && { shareEach }),
        ...(perProject !== undefined && { perProject }),
      });
      return;
    }
    if (locked.current) return;
    setError("");
    queueDraft({ ...current.current, ...patch(current.current) }, true);
  };
  const run = async (task: () => Promise<unknown>) => {
    if (locked.current) return;
    locked.current = true;
    setBusy(true);
    setError("");
    try {
      await draftWrites.current;
      if (!active.current) return;
      if (draftDirty.current) {
        await checkpoint({});
        draftDirty.current = false;
      }
      setError("");
      await task();
    } catch (e) {
      if (active.current) setError(String(e).replace(/^Error:\s*/, ""));
    } finally {
      locked.current = false;
      if (active.current) setBusy(false);
    }
  };
  const attempt = async (task: () => Promise<unknown>) => {
    if (locked.current) return false;
    locked.current = true;
    setBusy(true);
    setError("");
    try {
      await draftWrites.current;
      if (!active.current) return false;
      await task();
      return true;
    } catch {
      return false;
    } finally {
      locked.current = false;
      if (active.current) setBusy(false);
    }
  };
  useEffect(() => {
    if (draft.step !== "profile") return;
    let live = true;
    void command<AccountProfile>("profile")
      .then((value) => {
        if (live) setProfile(value);
      })
      .catch(() => {})
      .finally(() => {
        if (live) setProfileReady(true);
      });
    return () => {
      live = false;
    };
  }, [draft.step, command]);
  const introducing = draft.step === "profile" || draft.step === "setup";
  useEffect(() => {
    if (!introducing) return;
    let live = true;
    void command<{ invites: PendingInvite[] }>("pending-invites")
      .then((found) => {
        if (live) setInvites(found.invites ?? []);
      })
      .catch(() => {
        if (live) setInvites((known) => known ?? []);
      });
    return () => {
      live = false;
    };
  }, [introducing, command]);
  useEffect(() => {
    if (!["syncing", "retrying"].includes(draft.step)) return;
    let live = true;
    let timer: ReturnType<typeof setTimeout>;
    const poll = async () => {
      try {
        const saved = await command<OnboardingDraft>("progress");
        if (live && saved?.step) applyJob(saved);
      } catch (e) {
        if (live) setError(String(e));
      } finally {
        if (live) timer = setTimeout(() => void poll(), 800);
      }
    };
    void poll();
    return () => {
      live = false;
      clearTimeout(timer);
    };
  }, [draft.step, command, applyJob]);
  const waitingForNetwork = draft.step === "offline" && Boolean(draft.at);
  useEffect(() => {
    if (!waitingForNetwork) return;
    let live = true;
    const retry = () => {
      if (!live || current.current.step !== "offline") return;
      applyDraft({ ...current.current, step: "retrying" });
      void command<OnboardingDraft>("batch-sync", { retry: true }).then(
        (saved) => {
          if (active.current) applyJob(saved);
        },
        () => {
          if (active.current && current.current.step === "retrying") {
            applyDraft({ ...current.current, step: "offline" });
          }
        },
      );
    };
    const timer = setInterval(retry, 15_000);
    window.addEventListener("online", retry);
    return () => {
      live = false;
      clearInterval(timer);
      window.removeEventListener("online", retry);
    };
  }, [waitingForNetwork, command, applyDraft, applyJob]);
  const go = (step: OnboardingStep) =>
    current.current.at
      ? adjust({ at: "agents" })
      : void run(() =>
          checkpoint(
            step === "select"
              ? { step, projects: rankedProjects(current.current.projects) }
              : { step },
          ),
        );
  const historyWithFallback = useCallback(
    () =>
      command<DiscoveryResult>("discover").catch((): DiscoveryResult => ({
        projects: [],
        incomplete: true,
      })),
    [command],
  );
  const mergeDiscovery = useCallback(
    async (
      before: OnboardingDraft,
      history: DiscoveryResult,
      picks: DiscoveredProject[] = [],
    ) => {
      const pickedPaths = new Set(pickedRows(before).map((row) => row.path));
      const incomplete = history.incomplete || history.truncated;
      const rows = new Map(history.projects.map((row) => [row.path, row]));
      for (const pick of picks) {
        const latest = rows.get(pick.path);
        rows.set(pick.path, {
          ...pick,
          ...latest,
          readable: pick.readable,
          folderPick: true,
        });
      }
      const recheck: DiscoveredProject[] = [];
      const selected = new Set(before.selected);
      for (const saved of before.projects) {
        const isPick = pickedPaths.has(saved.path);
        const latest = rows.get(saved.path);
        if (latest) {
          if (isPick) rows.set(saved.path, { ...latest, folderPick: true });
          continue;
        }
        const savedT3 =
          /\/\.t3\/worktrees\/[^/]+\/[^/]+$/.test(saved.path) &&
          (saved.readable === false || selected.has(saved.path));
        if (isPick || incomplete || savedT3) {
          recheck.push(isPick ? { ...saved, folderPick: true } : saved);
        }
      }
      if (recheck.length) {
        const statuses = await command<
          Record<string, boolean | null | undefined>
        >("check-discovered-folders", {
          paths: recheck.map((row) => row.path),
          historyPaths: recheck
            .filter((row) => !row.folderPick)
            .map((row) => row.path),
        }).catch(() => null);
        for (const row of recheck) {
          const status = statuses?.[row.path];
          if (status === null) continue;
          if (status === true && !row.folderPick) {
            const folded = foldedProject(history, row.path);
            if (
              folded?.linkedWorktreePaths?.includes(row.path) &&
              rows.get(folded.path)?.readable !== false
            )
              continue;
          }
          rows.set(row.path, { ...row, readable: status ?? row.readable });
        }
      }
      return [...rows.values()];
    },
    [command],
  );
  const rescan = useCallback(async () => {
    const start = current.current;
    const history = await historyWithFallback();
    if (!active.current) return;
    const projects = await mergeDiscovery(start, history);
    const before = current.current;
    if (
      !active.current ||
      locked.current ||
      before.reviewed ||
      before.projects !== start.projects ||
      before.step !== start.step
    )
      return;
    const listed = new Set(projects.map((row) => row.path));
    const previous = new Set(start.selected);
    if (
      before.selected.some((path) => !previous.has(path) && !listed.has(path))
    )
      return;
    const next = reconcile(before, projects, history);
    const step = restoredDiscoveryStep(before, next.projects);
    if (
      step === before.step &&
      JSON.stringify(next.projects) === JSON.stringify(before.projects) &&
      JSON.stringify(next.selected) === JSON.stringify(before.selected)
    )
      return;
    queueDraft({ ...before, ...next, step }, false);
  }, [historyWithFallback, mergeDiscovery, queueDraft]);
  const restored = useRef(draft.step);
  const rescanned = useRef(false);
  useEffect(() => {
    if (rescanned.current || current.current.reviewed) return;
    if (!["select", "partial-access", "empty"].includes(restored.current))
      return;
    rescanned.current = true;
    void rescan();
  }, [rescan]);
  const find = async (paths?: string[], append = false) => {
    const before = current.current;
    applyDraft({ ...before, step: "scanning" });
    try {
      const results = paths
        ? await Promise.all(
            paths.map((path) =>
              command<DiscoveryResult>("discover", {
                path,
              }),
            ),
          )
        : [];
      const picks = results.flatMap((result) =>
        result.projects.map((project) => ({ ...project, folderPick: true })),
      );
      const history = !paths
        ? await command<DiscoveryResult>("discover")
        : append && pickedRows(before).length < before.projects.length
          ? await historyWithFallback()
          : { projects: [] };
      const discovered =
        append || !paths
          ? await mergeDiscovery(before, history, picks)
          : [
              ...new Map(
                [...history.projects, ...picks].map((row) => [row.path, row]),
              ).values(),
            ];
      const chosen = new Set(
        results.flatMap((result) =>
          result.projects.length === 1 && result.projects[0].readable !== false
            ? [result.projects[0].path]
            : [],
        ),
      );
      const { projects, selected } = reconcile(
        before,
        discovered,
        history,
        paths
          ? [...chosen].filter(
              (path) =>
                !before.projects.some(
                  (old) => old.path === path && old.readable !== false,
                ),
            )
          : [],
      );
      await checkpoint({
        projects,
        selected,
        folder: paths?.[0] ?? "",
        step: discoveryStep(projects),
        reviewed: false,
      });
      productAction()(
        "onboarding_discovery_completed",
        projects.length === 0
          ? "zero"
          : projects.length === 1
            ? "one"
            : "several",
      );
    } catch (e) {
      try {
        await checkpoint({ step: "access-error", folder: paths?.[0] ?? "" });
      } catch {
        if (active.current)
          applyDraft({
            ...before,
            step: "access-error",
            folder: paths?.[0] ?? "",
          });
      }
      throw e;
    }
  };
  const chooseFolder = (append = false, defaultPath?: string) =>
    void run(async () => {
      const result = await open({
        directory: true,
        multiple: true,
        title: "Choose project folders",
        defaultPath,
      });
      const paths = typeof result === "string" ? [result] : (result ?? []);
      if (paths.length) await find(paths, append);
    });
  const reviewSelection = async () => {
    const selected = readableSelection(current.current).map(
      (project) => project.path,
    );
    if (!selected.length) throw new Error("Choose at least one project.");
    const review = await command<
      Pick<OnboardingDraft, "catalog" | "matches" | "privateCloud">
    >("review", { paths: selected });
    productAction()("onboarding_selection_confirmed");
    const choices = Object.fromEntries(
      Object.entries(review.matches ?? {}).flatMap(([path, match]) => {
        const previous = current.current.choices?.[path];
        const sameRemote =
          current.current.matches?.[path]?.remoteKey === match.remoteKey;
        const stillAvailable =
          previous === "new" ||
          destinationCandidates(review, path).some(
            (project) => project.id === previous,
          );
        const suggested = destinationCandidates(review, path).some(
          (project) => project.id === match.suggestedId,
        )
          ? match.suggestedId
          : undefined;
        return [
          [
            path,
            match.connectedId ??
              (sameRemote && stillAvailable ? previous : undefined) ??
              suggested ??
              "new",
          ],
        ];
      }),
    );
    const privateCloud = review.privateCloud !== false;
    await checkpoint({
      step: "sharing",
      matches: review.matches,
      catalog: review.catalog,
      privateCloud,
      share:
        current.current.share && current.current.privateCloud === privateCloud
          ? current.current.share
          : defaultShare({ setup: current.current.setup, privateCloud }),
      choices,
      sourceChoices: Object.fromEntries(
        selected.flatMap((path) => {
          if (review.matches?.[path]?.connectedId) return [];
          const project = destinationCandidates(review, path).find(
            (project) => project.id === choices[path],
          );
          const previous = current.current.sourceChoices?.[path];
          const source = project?.sources?.some(
            (candidate) => candidate.id === previous,
          )
            ? previous
            : suggestedSource(
                project,
                current.current.projects.find((row) => row.path === path)
                  ?.name ?? "",
              );
          return source ? [[path, source]] : [];
        }),
      ),
      reviewed: false,
    });
  };
  const proceed = () => void run(reviewSelection);
  const sync = (retry = false) => {
    const recordConnected = retry ? undefined : productAction();
    void run(async () => {
      if (!retry) {
        const selected = readableSelection(current.current).map(
          (project) => project.path,
        );
        if (!selected.length) throw new Error("Choose at least one project.");
        await checkpoint({
          step: "syncing",
          at: "agents",
          selected,
          reviewed: true,
          sharing: current.current.sharing,
        });
      } else await checkpoint({ step: "retrying" });
      let recorded = false;
      const connected = recordConnected
        ? new Channel<boolean>((confirmed) => {
            if (!confirmed || recorded) return;
            recorded = true;
            recordConnected("source_connected");
          })
        : undefined;
      const record = productAction();
      record("onboarding_sync_started");
      void command<OnboardingDraft>("batch-sync", { retry }, connected)
        .then(async (next) => {
          if (next.step === "ready") record("onboarding_sync_completed");
          if (next.step === "sync-error" || next.step === "offline")
            record("onboarding_sync_failed");
          if (active.current) {
            applyJob(next);
            await refresh();
          }
        })
        .catch((e) => {
          record("onboarding_sync_failed");
          if (active.current) setError(String(e));
        });
    });
  };
  const complete = (projectId?: string, defer = false) =>
    void run(async () => {
      const record = productAction();
      await command("complete", { defer });
      record(defer ? "onboarding_deferred" : "onboarding_completed");
      if (!active.current) return;
      const connected = current.current.projects.find(
        (project) =>
          project.projectId && current.current.selected.includes(project.path),
      );
      if (projectId || connected?.projectId)
        onComplete(projectId ?? connected!.projectId!);
      await refresh();
    });
  const background = (enabled: boolean) =>
    void run(async () => {
      try {
        await invoke("background_agent", { enabled });
      } catch (e) {
        if (!enabled) throw e;
        if (String(e).includes("Enable Orka in macOS Login Items")) {
          await checkpoint({ step: "background-off" });
          return;
        }
        throw e;
      }
      await checkpoint({ step: "invite" });
      await refresh();
    });
  return {
    draft,
    profile,
    profileReady,
    busy,
    error,
    go,
    setProjectChoice: (path: string, id: string) =>
      updateChoices((value) => ({
        choices: { ...value.choices, [path]: id },
        sourceChoices: {
          ...value.sourceChoices,
          [path]:
            suggestedSource(
              destinationCandidates(value, path).find(
                (project) => project.id === id,
              ),
              value.projects.find((project) => project.path === path)?.name ??
                "",
            ) ?? "",
        },
      })),
    setSourceChoice: (path: string, id: string) =>
      updateChoices((value) => ({
        sourceChoices: { ...value.sourceChoices, [path]: id },
      })),
    setShare: (
      kind: ShareKind,
      change: Partial<ShareChoice[ShareKind]>,
      path?: string,
    ) =>
      updateChoices((value) => {
        const choice = shareFor(value, path);
        const next = { ...choice, [kind]: { ...choice[kind], ...change } };
        return value.perProject && path
          ? {
              shareEach: {
                ...value.shareEach,
                ...Object.fromEntries(
                  sharingPaths(value, path).map((folder) => [folder, next]),
                ),
              },
            }
          : { share: next };
      }),
    setPerProject: (perProject: boolean) =>
      updateChoices((value) => ({
        perProject,
        shareEach: perProject
          ? Object.fromEntries(
              readableSelection(value).map(({ path }) => [
                path,
                value.shareEach?.[path] ?? shareFor(value),
              ]),
            )
          : value.shareEach,
      })),
    startSharing: () =>
      current.current.at ? adjust({ at: "agents" }) : sync(),
    place: (
      at: OnboardingPlace,
      extra?: Pick<OnboardingDraft, "agentsSkipped">,
    ) => adjust({ ...extra, at }),
    setSharing: (
      kind: keyof Omit<OnboardingDraft["sharing"], "env">,
      enabled: boolean,
    ) =>
      updateChoices((value) => ({
        sharing: { ...value.sharing, [kind]: enabled },
      })),
    find: () => void run(() => find()),
    chooseFolder,
    retryFolder: () =>
      void run(() =>
        find(current.current.folder ? [current.current.folder] : undefined),
      ),
    restoreFolder: (path: string) =>
      void run(async () => {
        const chosen = await open({
          directory: true,
          multiple: false,
          defaultPath: path,
          title: "Give Orka access to this project folder",
        });
        if (!chosen) return;
        await command("folder-access", {
          path: chosen,
          expectedPath: path,
        });
        await checkpoint({ step: "retrying" });
        void command<OnboardingDraft>("batch-sync", { retry: true })
          .then((next) => {
            if (active.current) {
              applyDraft(next);
            }
          })
          .catch((e) => {
            if (active.current) setError(String(e));
          });
      }),
    proceed,
    sync,
    complete: () => complete(),
    defer: () => complete(undefined, true),
    completeProject: (id: string) => complete(id),
    background,
    invites,
    saveProfile: (input: AccountProfile) =>
      attempt(async () => {
        const value = await command<AccountProfile>("save-profile", input);
        setProfile(value);
        await checkpoint({ step: "setup" });
        await refresh();
      }),
    chooseSetup: (setup: "team" | "solo") =>
      attempt(() =>
        checkpoint({ step: "discover", setup, joinedProjectId: undefined }),
      ),
    joinInvite: (projectId: string) =>
      attempt(async () => {
        const joined = await command<{ id: string }>("accept-invite", {
          projectId,
        });
        await checkpoint({
          step: "ready",
          at: "agents",
          joinedProjectId: joined.id,
          setup: undefined,
        });
      }),
    joinLink: async (invite: { token: string; serviceUrl?: string }) => {
      try {
        await draftWrites.current;
        const result = await invoke<{ id: string }>("cloud_action", {
          action: "join",
          input: { ...invite, sharing: defaultSharing },
          onProgress: new Channel<{ waiting: boolean }>(() => {}),
        });
        await checkpoint({
          step: "ready",
          at: "agents",
          joinedProjectId: result.id,
          setup: undefined,
        });
        return true;
      } catch {
        return false;
      }
    },
    back: (step: OnboardingStep) => attempt(() => checkpoint({ step })),
    findProjects: () => void attempt(() => find()),
    addFolder: () =>
      chooseFolder(current.current.projects.length > 0, undefined),
    chooseShare: () => attempt(reviewSelection),
    giveAccess: async (path: string) => {
      let given = false;
      await attempt(async () => {
        const chosen = await open({
          directory: true,
          multiple: false,
          defaultPath: path,
          title: "Give Thencee access to this project folder",
        });
        if (!chosen) {
          given = true;
          return;
        }
        await command("folder-access", { path: chosen, expectedPath: path });
        const before = current.current;
        const projects = before.projects.map((row) =>
          row.path === path ? { ...row, readable: true } : row,
        );
        await checkpoint({ projects, step: discoveryStep(projects) });
        given = true;
      });
      return given;
    },
    defaultPlace: async () =>
      (await command<{ path: string }>("default-folder")).path,
    choosePlace: async (from: string) => {
      const chosen = await open({
        directory: true,
        multiple: false,
        defaultPath: from || undefined,
        title: "Choose where the project folder goes",
      });
      return typeof chosen === "string" ? chosen : null;
    },
    createProject: async (name: string, place: string) => {
      let outcome:
        "created" | "closed" | "name" | "place" | "exists" | "other" = "closed";
      await attempt(async () => {
        const made = await command<{
          path?: string;
          problem?: "name" | "place" | "exists" | "other";
        }>("create-folder", { name, parent: place });
        if (!made.path) {
          outcome = made.problem ?? "other";
          return;
        }
        const found = await command<DiscoveryResult>("discover", {
          path: made.path,
        }).catch((): DiscoveryResult => ({ projects: [] }));
        const row: DiscoveredProject = {
          path: made.path,
          displayPath: made.path,
          name,
          sources: [],
          ...found.projects.find((project) => project.path === made.path),
          readable: true,
          folderPick: true,
          created: true,
        };
        const before = current.current;
        const projects = rankedProjects([
          ...before.projects.filter((project) => project.path !== row.path),
          row,
        ]);
        await checkpoint({
          projects,
          selected: [...new Set([...before.selected, row.path])],
          step: discoveryStep(projects),
          folder: "",
          reviewed: false,
        });
        outcome = "created";
      });
      return outcome;
    },
    toggle: (path: string) =>
      updateChoices((value) => ({
        selected: value.selected.includes(path)
          ? value.selected.filter((p) => p !== path)
          : [...value.selected, path],
      })),
    toggleVisible: (paths: string[]) =>
      updateChoices((value) => {
        const selected = new Set(value.selected);
        if (paths.every((path) => selected.has(path))) {
          for (const path of paths) selected.delete(path);
        } else {
          for (const path of paths) selected.add(path);
        }
        return { selected: [...selected] };
      }),
    openSettings: () =>
      void run(() =>
        command("open-settings", {
          kind: draft.step === "access-error" ? "privacy" : "login",
        }),
      ),
    locationFound: async () =>
      (await command<{ ok: boolean }>("app-location")).ok,
  };
}
