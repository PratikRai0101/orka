import React, { useEffect, useRef, useState } from "react";
import type { Project, ProjectResource, Snapshot } from "../../types.js";
import { invoke } from "../platform/product-command.js";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import type { OnboardingToastKind } from "../platform/onboarding-vocabulary.js";
import { activeSources } from "../projects/project-sources.js";
import { useRepositoryCommand } from "../projects/use-repositories.js";
import {
  OnboardingToastProvider,
  OnboardingToastSlot,
  useOnboardingToast,
} from "../ui/onboarding/toast.js";
import {
  BackgroundSyncModal,
  type BackgroundModalState,
} from "./background-modal.js";
import { HomeChecklist, type HomeStep } from "./home-checklist.js";
import {
  nothingShared,
  promptActivity,
  promptSet,
  promptSets,
  promptText,
  promptWorked,
  readableSelection,
  type AgentActivity,
  type OnboardingDraft,
} from "./model.js";
import { agentStatus, beginAgentSetup, localAgents } from "./use-agents.js";
import { onboardingCommand } from "./use-onboarding.js";
import "./home.css";

export const COPIED_MS = 2000;

export interface HomeActions {
  settings: (section: "connections" | "sync" | "members") => void;
  projectSettings: (section: "sharing" | "folder") => void;
  repository: () => void;
  sessions: () => void;
  open: (resource: ProjectResource) => void;
}

interface Parts {
  checklist: React.ReactNode;
  toast: React.ReactNode;
}

type Scope = { user: string | null; service?: string };

const asked = new Set<string>();

function useGitHub(state: Snapshot) {
  const call = useRepositoryCommand(state);
  const [enabled, setEnabled] = useState<boolean | null>(null);
  useEffect(() => {
    let live = true;
    void call<{ enabled: boolean }>("capabilities").then(
      (value) => {
        if (live) setEnabled(value.enabled);
      },
      () => {
        if (live) setEnabled(false);
      },
    );
    return () => {
      live = false;
    };
  }, [call]);
  return enabled;
}

function useSignals(
  scope: Scope,
  projectId: string,
  kind: keyof AgentActivity,
  promptProjectId?: string,
) {
  const [agents, setAgents] = useState<{
    count: number;
    activity: AgentActivity | null;
  } | null>(null);
  const [invited, setInvited] = useState(false);
  const { user, service } = scope;
  useEffect(() => {
    let live = true;
    const context = { user, service };
    const read = () => {
      void Promise.all([
        agentStatus(context, kind, promptProjectId).catch(() => null),
        localAgents(),
      ]).then(([status, local]) => {
        if (live)
          setAgents({
            count: local.length + (status?.hosted?.connected?.length ?? 0),
            activity: status?.activity ?? null,
          });
      });
      void onboardingCommand<{
        invited?: { projectIds?: string[] }[];
      }>("invites", { projectIds: [projectId] }, context).then(
        (found) => {
          if (live)
            setInvited(
              (found?.invited ?? []).some((entry) =>
                entry.projectIds?.includes(projectId),
              ),
            );
        },
        () => {},
      );
    };
    read();
    window.addEventListener("focus", read);
    return () => {
      live = false;
      window.removeEventListener("focus", read);
    };
  }, [user, service, projectId, kind, promptProjectId]);
  return { agents, invited };
}

export function HomeSetup({
  state,
  project,
  resources,
  refresh,
  actions,
  children,
}: {
  state: Snapshot;
  project: Project;
  resources: ProjectResource[];
  refresh: () => Promise<unknown>;
  actions: HomeActions;
  children: (parts: Parts) => React.ReactNode;
}) {
  const home = state.onboarding?.home;
  if (!home || state.onboarding?.active)
    return <>{children({ checklist: null, toast: null })}</>;
  return (
    <OnboardingToastProvider
      onShow={(kind) =>
        onboardingEvents.toast(
          kind.startsWith("background") ? "background_sync" : "home",
          kind as OnboardingToastKind,
        )
      }
    >
      <HomeSetupBody
        home={home}
        state={state}
        project={project}
        resources={resources}
        refresh={refresh}
        actions={actions}
      >
        {children}
      </HomeSetupBody>
    </OnboardingToastProvider>
  );
}

function HomeSetupBody({
  home,
  state,
  project,
  resources,
  refresh,
  actions,
  children,
}: {
  home: OnboardingDraft;
  state: Snapshot;
  project: Project;
  resources: ProjectResource[];
  refresh: () => Promise<unknown>;
  actions: HomeActions;
  children: (parts: Parts) => React.ReactNode;
}) {
  const toast = useOnboardingToast();
  const scope = { user: state.user, service: state.config?.apiUrl };
  const key = `${scope.user}:${scope.service}`;
  const chosen = readableSelection(home);
  const set = promptSet(home);
  const kind = promptActivity(set);
  const promptProject =
    set === "c"
      ? chosen.find((candidate) => candidate.status !== "skipped")
      : undefined;
  const { agents, invited } = useSignals(
    scope,
    project.id,
    kind,
    promptProject?.projectId,
  );
  const github = useGitHub(state);
  const [copied, setCopied] = useState<string | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const backgroundOn = state.background === true;
  const [modal, setModal] = useState<BackgroundModalState | null>(() =>
    !home.backgroundAsked && !backgroundOn && !asked.has(key) ? "ask" : null,
  );
  const settingsReturn = useRef<(() => void) | undefined>(undefined);
  useEffect(
    () => () => {
      clearTimeout(timer.current);
      settingsReturn.current?.();
    },
    [],
  );
  const stopWaiting = () => {
    settingsReturn.current?.();
    settingsReturn.current = undefined;
  };
  useEffect(() => {
    if (!modal || asked.has(key)) return;
    asked.add(key);
    void onboardingCommand(
      "adjust",
      { backgroundAsked: true },
      { user: state.user, service: state.config?.apiUrl },
    ).catch(() => {});
  }, [modal, key, state.user, state.config?.apiUrl]);

  const flash = (id: string) => {
    clearTimeout(timer.current);
    setCopied(id);
    timer.current = setTimeout(() => setCopied(null), COPIED_MS);
  };
  const copyPrompt = () => {
    onboardingEvents.control("home", "prompt_copy", "first");
    void beginAgentSetup(scope, kind, promptProject?.projectId).catch(() => {});
    void navigator.clipboard
      .writeText(promptText(promptSets[set][0], promptProject?.name))
      .then(
        () => flash("prompt"),
        () =>
          toast.show({ kind: "other", message: "Couldn’t copy the prompt." }),
      );
  };
  const copyLink = async () => {
    onboardingEvents.control("home", "invite_copy_link");
    toast.clear("invite_copy");
    let url: string;
    try {
      const made = await invoke<{ token: string; url?: string }>(
        "cloud_action",
        { action: "invite", input: { projectId: project.id } },
      );
      url = made.url ?? `orka://join/${made.token}`;
    } catch {
      toast.show({
        kind: "invite_copy",
        message: "Couldn’t make the invite link.",
        action: { label: "Try again", onClick: () => void copyLink() },
      });
      return;
    }
    try {
      await navigator.clipboard.writeText(url);
      flash("invite");
    } catch {
      toast.show({
        kind: "invite_copy",
        message: `Couldn’t copy. Select the link: ${url.replace(/^https?:\/\//, "")}`,
      });
    }
  };

  const sharingOff =
    chosen.length > 0 &&
    nothingShared(
      home,
      chosen.map((row) => row.path),
    );
  const shared = Boolean(
    project.sharing &&
    (project.sharing.memory ||
      project.sharing.skill ||
      project.sharing.session ||
      project.sharing.plan),
  );
  const members =
    state.governance?.find((entry) => entry.projectId === project.id)?.catalog
      .members?.length ?? 0;
  const repository = activeSources(project.sources).some(
    (source) => source.repository,
  );
  const teammateSkill = resources.find(
    (item) =>
      item.projectId === project.id &&
      item.kind === "skill" &&
      !item.deleted &&
      !item.local &&
      Boolean(item.owner) &&
      item.owner !== state.user,
  );
  const view = (go: () => void) => () => {
    onboardingEvents.control("home", "view");
    go();
  };
  const step = (
    id: HomeStep["id"],
    title: string,
    done: boolean,
    todo: Pick<HomeStep, "label" | "icon" | "onAction">,
    review: () => void,
  ): HomeStep =>
    done
      ? { id, title, state: "done", label: "View", onAction: view(review) }
      : copied === id
        ? { id, title, state: "todo", ...todo, label: "Copied", icon: "copied" }
        : { id, title, state: "todo", ...todo };
  const steps: HomeStep[] = [
    ...(sharingOff
      ? [
          step(
            "sharing",
            "Turn on sharing",
            shared,
            {
              label: "Turn on",
              onAction: () => {
                onboardingEvents.control("home", "type_toggle", "on");
                actions.projectSettings("sharing");
              },
            },
            () => actions.projectSettings("sharing"),
          ),
        ]
      : []),
    step(
      "prompt",
      "Run your first prompt",
      Boolean(agents?.activity && promptWorked(set, agents.activity)),
      { label: "Copy", icon: "copy", onAction: copyPrompt },
      actions.sessions,
    ),
    step(
      "background",
      "Turn on background sync",
      backgroundOn,
      {
        label: "Turn on",
        onAction: () => {
          onboardingEvents.control("home", "background_on");
          setModal("ask");
        },
      },
      () => actions.settings("sync"),
    ),
    step(
      "invite",
      "Invite a teammate",
      invited || members > 1,
      {
        label: "Copy link",
        icon: "link",
        onAction: () => void copyLink(),
      },
      () => actions.settings("members"),
    ),
    ...(github === false && !repository
      ? []
      : [
          step(
            "github",
            "Connect a GitHub repo",
            repository,
            {
              label: "Connect",
              icon: "link",
              onAction: () => {
                onboardingEvents.control("home", "github");
                actions.repository();
              },
            },
            () => actions.projectSettings("folder"),
          ),
        ]),
    teammateSkill
      ? {
          id: "skill",
          title: "Try a teammate’s skill",
          state: "todo",
          label: "View",
          onAction: view(() => actions.open(teammateSkill)),
        }
      : {
          id: "skill",
          title: "Try a teammate’s skill",
          state: "locked",
          label: "Invite",
          onAction: () => {},
        },
    step(
      "agent",
      "Connect a second agent",
      (agents?.count ?? 0) >= 2,
      {
        label: "Connect",
        onAction: () => {
          onboardingEvents.control("home", "agent_connect");
          actions.settings("connections");
        },
      },
      () => actions.settings("connections"),
    ),
  ];

  const turnOn = async (done?: () => void) => {
    setModal("turning");
    toast.clear("background_on");
    let result: { on: boolean; problem?: string } | null;
    try {
      result = await onboardingCommand<{ on: boolean; problem?: string }>(
        "background",
        {},
        scope,
      );
    } catch {
      setModal("ask");
      toast.show({
        kind: "background_on",
        message: "Couldn’t turn on background sync.",
        action: {
          label: "Try again",
          onClick: () => {
            onboardingEvents.control("background_sync", "toast_action");
            void turnOn(done);
          },
        },
      });
      return;
    }
    if (!result?.on) {
      setModal("settings");
      return;
    }
    done?.();
    setModal(null);
    void refresh();
    toast.show({
      kind: "background_enabled",
      message: "Background sync is on.",
      tone: "neutral",
    });
  };
  return (
    <>
      {children({
        checklist: <HomeChecklist steps={steps} />,
        toast: modal ? null : (
          <div className="ob-home-toast">
            <OnboardingToastSlot />
          </div>
        ),
      })}
      {modal && (
        <BackgroundSync
          state={modal}
          solo={home.setup === "solo"}
          onTurnOn={(done) => void turnOn(done)}
          onOpenSettings={(done) => {
            void onboardingCommand(
              "open-settings",
              { kind: "login" },
              scope,
            ).catch(() => {});
            stopWaiting();
            const back = () => {
              stopWaiting();
              void turnOn(done);
            };
            window.addEventListener("focus", back);
            settingsReturn.current = () =>
              window.removeEventListener("focus", back);
          }}
          onClose={() => {
            stopWaiting();
            toast.clear();
            setModal(null);
          }}
        />
      )}
    </>
  );
}

function BackgroundSync({
  state,
  solo,
  onTurnOn,
  onOpenSettings,
  onClose,
}: {
  state: BackgroundModalState;
  solo: boolean;
  onTurnOn: (done: () => void) => void;
  onOpenSettings: (done: () => void) => void;
  onClose: () => void;
}) {
  const step = useOnboardingStep("background_sync");
  const [left, setLeft] = useState<number | null>(null);
  useEffect(() => {
    const place = () => {
      const canvas = document.querySelector(".project-home");
      setLeft(canvas ? canvas.getBoundingClientRect().left + 16 : null);
    };
    place();
    window.addEventListener("resize", place);
    return () => window.removeEventListener("resize", place);
  }, []);
  return (
    <BackgroundSyncModal
      state={state}
      solo={solo}
      toast={
        <div
          className="ob-background__toast"
          style={left === null ? undefined : { left }}
        >
          <OnboardingToastSlot />
        </div>
      }
      onTurnOn={() => {
        onboardingEvents.control("background_sync", "background_on");
        onTurnOn(step.completed);
      }}
      onOpenSettings={() => {
        onboardingEvents.control("background_sync", "open_system_settings");
        onOpenSettings(step.completed);
      }}
      onNotNow={() => {
        onboardingEvents.control("background_sync", "background_not_now");
        step.skipped();
        onClose();
      }}
    />
  );
}
