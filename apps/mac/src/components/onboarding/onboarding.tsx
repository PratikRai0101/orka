import { useProductView } from "../platform/desktop-usage.js";
import { ArrowRightIcon, FolderIcon, UserPlusIcon } from "lucide-react";
import React, {
  useEffect,
  useEffectEvent,
  useMemo,
  useRef,
  useState,
} from "react";
import * as Dialog from "@radix-ui/react-dialog";
import { Button } from "../ui/button.js";
import { TextField } from "../ui/text-field.js";
import { Icon } from "../ui/icon.js";
import { PermissionSelect } from "../access/permission-select.js";
import { SharingModeSelect } from "../projects/project-sharing.js";
import {
  OnboardingError,
  onboardingAsset,
} from "../account/onboarding-auth-layout.js";
import type { Snapshot } from "../../types.js";
import { LocationStep } from "./location-step.js";
import { ProfileStep } from "./profile-step.js";
import { ProjectsStep } from "./projects-step.js";
import { SetupStep } from "./setup-step.js";
import { SharingStep } from "./sharing-step.js";
import { AgentsStep, type AgentId } from "./agents-step.js";
import { InviteStep } from "./invite-step.js";
import { WelcomeStep } from "./welcome-step.js";
import { JoinLink } from "./join-dialog.js";
import { previousStep } from "./flow.js";
import { PromptStep } from "./prompt-step.js";
import { beginAgentSetup, useAgentActivity, useAgents } from "./use-agents.js";
import { useInvites } from "./use-invites.js";
import { OnboardingToastProvider } from "../ui/onboarding/toast.js";
import {
  countBucket,
  onboardingEvents,
} from "../platform/onboarding-events.js";
import type { OnboardingToastKind } from "../platform/onboarding-vocabulary.js";
import { RecoveryStep } from "./recovery-step.js";
import {
  activityTime,
  destinationCandidates,
  frameForStep,
  rankedProjects,
  readableSelection,
  suggestedSource,
  promptActivity,
  promptSet,
  promptWorked,
  syncState,
  type DiscoveredProject,
  type OnboardingStep,
} from "./model.js";
import { useOnboarding } from "./use-onboarding.js";
import { ProjectInviteDialog } from "../projects/project-invite-dialog.js";
import "./onboarding.css";
import { RepositoryOnboarding } from "../projects/repository-onboarding.js";
import { useRepositoryCommand } from "../projects/repository-connections.js";
import { firstSyncLabel } from "../sync/sync-queue.js";
import { UpdatedTime } from "../ui/updated-time.js";

const descriptions = {
  memory: ["Memories", "Project instructions and knowledge."],
  session: ["Sessions", "Conversations from your coding tools."],
  plan: ["Plans", "Saved files and conversation plans."],
  skill: ["Skills", "Reusable instructions and files."],
};
export function Onboarding({
  state,
  refresh,
  onComplete,
  invite,
}: {
  state: Snapshot;
  refresh: () => Promise<void>;
  onComplete: (projectId: string) => void;
  invite?: { link: string; onClose: () => void };
}) {
  const flow = useOnboarding(state, refresh, onComplete);
  const entry = useRef(
    state.onboarding?.draft?.deferred ||
      (state.onboarding?.draft?.step &&
        state.onboarding.draft.step !== "profile")
      ? ("onboarding_resumed" as const)
      : ("onboarding_started" as const),
  );
  useProductView(entry.current);
  return (
    <>
      {currentScreen(state, refresh, flow)}
      {invite && (
        <OnboardingToastProvider
          key={invite.link}
          onShow={(kind) =>
            onboardingEvents.toast("join", kind as OnboardingToastKind)
          }
        >
          <JoinLink
            link={invite.link}
            service={state.config?.apiUrl}
            onJoin={flow.joinLink}
            onClose={invite.onClose}
          />
        </OnboardingToastProvider>
      )}
    </>
  );
}

function currentScreen(
  state: Snapshot,
  refresh: () => Promise<void>,
  flow: ReturnType<typeof useOnboarding>,
) {
  const step = flow.draft.step;
  if (step === "location")
    return (
      <LocationStep
        check={flow.locationFound}
        onFound={() => flow.go("profile")}
      />
    );
  if (step === "profile")
    return (
      <OnboardingToastProvider
        key="profile"
        onShow={(kind) =>
          onboardingEvents.toast("profile", kind as OnboardingToastKind)
        }
      >
        <ProfileStep
          profile={flow.profile}
          ready={flow.profileReady}
          busy={flow.busy}
          onSave={flow.saveProfile}
        />
      </OnboardingToastProvider>
    );
  if (step === "setup")
    return (
      <OnboardingToastProvider
        key="setup"
        onShow={(kind) =>
          onboardingEvents.toast("setup", kind as OnboardingToastKind)
        }
      >
        <SetupStep
          invites={flow.invites}
          saved={flow.draft.setup}
          busy={flow.busy}
          onChoose={flow.chooseSetup}
          onJoin={flow.joinInvite}
          onBack={() => void flow.back("profile")}
        />
      </OnboardingToastProvider>
    );
  if (
    [
      "discover",
      "folder",
      "scanning",
      "empty",
      "access-error",
      "partial-access",
      "select",
      "projects",
    ].includes(step)
  )
    return (
      <OnboardingToastProvider
        key="projects"
        onShow={(kind) =>
          onboardingEvents.toast("projects", kind as OnboardingToastKind)
        }
      >
        <ProjectsStep
          step={step}
          projects={flow.draft.projects}
          selected={flow.draft.selected}
          folder={flow.draft.folder}
          busy={flow.busy}
          onFind={flow.findProjects}
          onAddFolder={flow.addFolder}
          onRetryFolder={flow.retryFolder}
          onOpenSettings={flow.openSettings}
          onToggle={flow.toggle}
          onGiveAccess={flow.giveAccess}
          defaultPlace={flow.defaultPlace}
          choosePlace={flow.choosePlace}
          onCreate={flow.createProject}
          onContinue={flow.chooseShare}
          onBack={() => void flow.back("setup")}
        />
      </OnboardingToastProvider>
    );
  const at = flow.draft.at;
  if (at === "agents")
    return (
      <OnboardingToastProvider
        key="agents"
        onShow={(kind) =>
          onboardingEvents.toast("agents", kind as OnboardingToastKind)
        }
      >
        <AgentsScreen state={state} flow={flow} />
      </OnboardingToastProvider>
    );
  if (at === "prompt") return <PromptScreen state={state} flow={flow} />;
  if (at === "welcome") return <WelcomeScreen flow={flow} />;
  if (at && at !== "sharing")
    return (
      <OnboardingToastProvider
        key="invite"
        onShow={(kind) =>
          onboardingEvents.toast("invite", kind as OnboardingToastKind)
        }
      >
        <InviteScreen
          state={state}
          flow={flow}
          onBack={() =>
            flow.place(flow.draft.agentsSkipped ? "agents" : "prompt")
          }
        />
      </OnboardingToastProvider>
    );
  if (at === "sharing" || step === "sharing" || step === "review")
    return (
      <OnboardingToastProvider
        key="sharing"
        onShow={(kind) =>
          onboardingEvents.toast("sharing", kind as OnboardingToastKind)
        }
      >
        <SharingStep
          draft={flow.draft}
          projects={readableSelection(flow.draft)}
          busy={flow.busy}
          failed={Boolean(flow.error)}
          onShare={flow.setShare}
          onPerProject={flow.setPerProject}
          onDestination={flow.setProjectChoice}
          onContinue={flow.startSharing}
          onBack={() => flow.go("select")}
        />
      </OnboardingToastProvider>
    );
  return <LegacyOnboarding state={state} flow={flow} refresh={refresh} />;
}

function afterAgents(flow: ReturnType<typeof useOnboarding>) {
  flow.place(
    flow.draft.joinedProjectId || flow.draft.setup === "solo"
      ? "welcome"
      : "invite",
  );
}

function WelcomeScreen({ flow }: { flow: ReturnType<typeof useOnboarding> }) {
  const { draft } = flow;
  const joined = draft.joinedProjectId;
  const back = previousStep("welcome", {
    setup: draft.setup,
    joined: Boolean(joined),
    agentsSkipped: draft.agentsSkipped,
  });
  return (
    <WelcomeStep
      busy={flow.busy}
      onBack={() =>
        flow.place(
          back === "invite" || back === "prompt" || back === "agents"
            ? back
            : "agents",
        )
      }
      onOpen={() => {
        const chosen = readableSelection(draft);
        const created = chosen.filter((project) => project.created).length;
        onboardingEvents.finished(
          joined ? "invited" : (draft.setup ?? "team"),
          !chosen.length
            ? "none"
            : created === chosen.length
              ? "created"
              : created
                ? "mixed"
                : "scanned",
          draft.agentsSkipped ? "none" : promptSet(draft),
        );
        if (joined) flow.completeProject(joined);
        else flow.complete();
      }}
    />
  );
}

function AgentsScreen({
  state,
  flow,
}: {
  state: Snapshot;
  flow: ReturnType<typeof useOnboarding>;
}) {
  const agents = useAgents({
    user: state.user,
    service: state.config?.apiUrl,
  });
  return (
    <AgentsStep
      states={agents.states}
      busy={agents.busy}
      sync={syncState(flow.draft)}
      backDisabled={Boolean(flow.draft.joinedProjectId)}
      onConnect={agents.connect}
      onSetUp={agents.setUp}
      onContinue={() => {
        const connected = Object.entries(agents.states).filter(
          ([, state]) => state === "connected" || state === "copied",
        );
        onboardingEvents.choice("agent_count", countBucket(connected.length));
        for (const [id] of connected)
          onboardingEvents.choice("agent", id as AgentId);
        onboardingEvents.choice("prompt_set", promptSet(flow.draft));
        flow.place("prompt", { agentsSkipped: false });
      }}
      onSkip={() => {
        onboardingEvents.choice("prompt_set", "none");
        flow.place(
          flow.draft.joinedProjectId || flow.draft.setup === "solo"
            ? "welcome"
            : "invite",
          { agentsSkipped: true },
        );
      }}
      onBack={() => flow.place("sharing")}
    />
  );
}

function PromptScreen({
  state,
  flow,
}: {
  state: Snapshot;
  flow: ReturnType<typeof useOnboarding>;
}) {
  const set = promptSet(flow.draft);
  const scope = { user: state.user, service: state.config?.apiUrl };
  const kind = promptActivity(set);
  const project = set === "c"
    ? readableSelection(flow.draft).find((project) => project.status !== "skipped")
    : undefined;
  const activity = useAgentActivity(
    scope,
    (seen) => promptWorked(set, seen),
    kind,
    project?.projectId,
  );
  return (
    <PromptStep
      set={set}
      state={activity}
      last={flow.draft.setup === "solo" || Boolean(flow.draft.joinedProjectId)}
      projectName={project?.name}
      onCopy={() => {
        void beginAgentSetup(scope, kind, project?.projectId).catch(() => {});
      }}
      onContinue={() => afterAgents(flow)}
      onLater={() => afterAgents(flow)}
      onBack={() => flow.place("agents")}
    />
  );
}

function InviteScreen({
  state,
  flow,
  onBack,
}: {
  state: Snapshot;
  flow: ReturnType<typeof useOnboarding>;
  onBack: () => void;
}) {
  const projects = readableSelection(flow.draft).flatMap((project) =>
    project.projectId ? [{ id: project.projectId, name: project.name }] : [],
  );
  const invites = useInvites(
    { user: state.user, service: state.config?.apiUrl },
    projects,
  );
  return (
    <InviteStep
      projects={projects}
      choice={invites.choice}
      all={invites.all}
      emailAvailable={invites.emailAvailable}
      invited={invites.invited}
      link={invites.link}
      sync={syncState(flow.draft)}
      busy={flow.busy}
      onChoose={(projectId) => invites.choose(projectId)}
      onSend={(emails, projectId) => invites.send(emails, projectId)}
      onLink={(projectId) => invites.makeLink(projectId)}
      onFinish={() => flow.place("welcome")}
      onBack={onBack}
    />
  );
}

function LegacyOnboarding({
  state,
  flow,
  refresh,
}: {
  state: Snapshot;
  flow: ReturnType<typeof useOnboarding>;
  refresh: () => Promise<void>;
}) {
  const { draft, busy, error } = flow;
  const step = draft.step;
  useProductView(`onboarding_step_viewed:${step.replaceAll("-", "_")}`);
  const repositoryCall = useRepositoryCommand(state);
  const [repositoryEnabled, setRepositoryEnabled] = useState(false);
  const [githubSetup, setGithubSetup] = useState(false);
  useEffect(() => {
    let canceled = false;
    void repositoryCall<{ enabled: boolean }>("capabilities")
      .then((value) => {
        if (!canceled) setRepositoryEnabled(value.enabled);
      })
      .catch(() => {});
    return () => {
      canceled = true;
    };
  }, [repositoryCall]);
  const [showProgress, setShowProgress] = useState(true);
  const [inviteProject, setInviteProject] = useState<{
    id: string;
    name: string;
  } | null>(null);
  const [search, setSearch] = useState("");
  const title = useRef<HTMLHeadingElement>(null);
  const continueAfterSync = useEffectEvent(() =>
    flow.go(state.background ? "invite" : "background"),
  );
  useEffect(() => {
    title.current?.focus();
    setShowProgress(true);
  }, [step, githubSetup]);
  useEffect(() => {
    if (step !== "ready" || !showProgress) return;
    const timer = setTimeout(() => {
      setShowProgress(false);
      continueAfterSync();
    }, 1500);
    return () => clearTimeout(timer);
  }, [step, showProgress]);
  const projects =
    step === "select" || step === "review"
      ? readableSelection(draft)
      : draft.projects.filter((p) => draft.selected.includes(p.path));
  const syncing = step === "syncing" || step === "retrying";
  const progressOpen =
    step === "scanning" ||
    (syncing && showProgress) ||
    (step === "ready" && showProgress);
  const now = new Date();
  const query = search.trim().toLowerCase();
  // A restored review can return to the picker without running discovery again.
  const pickerProjects = useMemo(
    () => (step === "select" ? rankedProjects(draft.projects) : draft.projects),
    [draft.projects, step],
  );
  const visibleProjects = pickerProjects.filter((p) =>
    [p.repository, p.name, p.path, p.displayPath].some((value) =>
      value?.toLowerCase().includes(query),
    ),
  );
  const visiblePaths = visibleProjects
    .filter((p) => p.readable !== false)
    .map((p) => p.path);
  const needsChoice = projects.some(({ path, name }) => {
    if (draft.matches?.[path]?.connectedId) return false;
    const candidates = destinationCandidates(draft, path);
    const choice = draft.choices?.[path];
    if (candidates.length && !choice) return true;
    const project = candidates.find((p) => p.id === choice);
    return Boolean(
      (project?.sources?.filter((source) => !source.removedAt).length ?? 0) >
        1 && !(draft.sourceChoices?.[path] || suggestedSource(project, name)),
    );
  });
  const synced = projects.filter(
    (project) => project.status === "synced",
  ).length;
  const starting = projects.find((project) => project.status === "scheduled");
  const syncStage = projects.some(
    (p) => p.status === "connecting" || p.status === "creating",
  )
    ? "Connecting project folders"
    : projects.some((p) => p.status === "scanning")
      ? "Checking local resources"
      : starting && !projects.some((p) => p.status === "syncing")
        ? "Waiting to start first sync"
        : "Syncing selected resources";
  const reviewPending = projects.some(
    (project) => (project.reviewPending ?? 0) > 0,
  );
  const stage = [
    "discover",
    "scanning",
    "select",
    "empty",
    "access-error",
    "folder",
    "partial-access",
  ].includes(step)
    ? 1
    : step === "invite"
      ? 3
      : 2;
  const go = (next: OnboardingStep) => flow.go(next);
  const avatar =
    flow.profile?.avatarData ??
    flow.profile?.avatarPreview ??
    state.accountProfile?.avatarData ??
    state.accountProfile?.avatarPreview ??
    onboardingAsset("profile-placeholder.png");
  const header = (
    heading: string,
    description: string,
    asset: string = "project-folder.png",
    progress = false,
  ) => (
    <div className="onboarding-flow__heading-group">
      {progress && (
        <div
          className="onboarding-flow__steps-progress"
          aria-label="Project setup"
        >
          <span />
          <span />
        </div>
      )}
      <div className="onboarding-flow__heading">
        <div
          className={`onboarding-flow__illustration${asset === "project-folder.png" ? " onboarding-flow__illustration--folder" : ""}`}
          aria-hidden="true"
        >
          <img
            src={onboardingAsset(asset)}
            srcSet={`${onboardingAsset(asset.replace(".png", "@2x.png"))} 2x`}
            alt=""
          />
        </div>
        <div className="onboarding-flow__copy">
          <h1 ref={title} tabIndex={-1}>
            {heading}
          </h1>
          <p>{description}</p>
        </div>
      </div>
    </div>
  );
  const actions = (
    back: () => void,
    primary: React.ReactNode,
    onPrimary: () => void,
    disabled = false,
  ) => (
    <div className="onboarding-flow__actions">
      <Button disabled={busy || syncing} onClick={back}>
        Back
      </Button>
      <Button variant="primary" disabled={busy || disabled} onClick={onPrimary}>
        {primary}
      </Button>
    </div>
  );
  const syncChoices = (
    <>
      {step === "review" && (
        <div
          className="onboarding-flow__destinations"
          aria-label="Project destinations"
        >
          {projects.map(({ path, displayPath, name }) => {
            const match = draft.matches?.[path];
            const choice = draft.choices?.[path] ?? "";
            const candidates = destinationCandidates(draft, path);
            const project = candidates.find((p) => p.id === choice);
            const suggestion = candidates.find(
              (p) => p.id === match?.suggestedId,
            );
            const destinations = suggestion
              ? [suggestion, ...candidates.filter((p) => p !== suggestion)]
              : candidates;
            const sources = (project?.sources ?? []).filter(
              (source) => !source.removedAt,
            );
            return (
              <div className="onboarding-flow__match" key={path}>
                <div className="onboarding-flow__project-details">
                  <strong>{name}</strong>
                  <small title={path}>{displayPath}</small>
                </div>
                {match?.connectedId || !destinations.length ? (
                  <p>
                    {match?.connectedId
                      ? `Connected to ${project?.name ?? match.connectedName ?? "an existing project"}`
                      : `Create a project named ${name}`}
                  </p>
                ) : (
                  <PermissionSelect
                    label={`Connect ${name} to project`}
                    placeholder="Choose an Orka project"
                    value={choice}
                    disabled={busy}
                    options={[
                      ...destinations.map((p) => ({
                        value: p.id,
                        label:
                          p.id === match?.suggestedId
                            ? `${p.name} · Suggested match`
                            : `${p.name} · ${p.role === "owner" ? "Owner" : "Member"}`,
                      })),
                      { value: "new", label: "Create a separate project" },
                    ]}
                    onChange={(id) => flow.setProjectChoice(path, id)}
                  />
                )}
                {sources.length > 1 && !match?.connectedId && (
                  <PermissionSelect
                    label={`Repository for ${name}`}
                    placeholder="Choose a repository"
                    value={
                      draft.sourceChoices?.[path] ||
                      suggestedSource(project, name) ||
                      ""
                    }
                    disabled={busy}
                    options={sources.map((source) => ({
                      value: source.id,
                      label: source.name,
                    }))}
                    onChange={(id) => flow.setSourceChoice(path, id)}
                  />
                )}
              </div>
            );
          })}
        </div>
      )}
      <div className="onboarding-flow__sharing-list">
        {(
          Object.entries(descriptions) as [
            keyof typeof descriptions,
            string[],
          ][]
        ).map(([kind, [name, description]]) => (
          <div className="onboarding-flow__sharing-row" key={kind}>
            <img
              src={onboardingAsset(`sync-${kind}.svg`)}
              width={16}
              height={16}
              alt=""
            />
            <span>
              <strong>{name}</strong>
              <small>{description}</small>
            </span>
            <SharingModeSelect
              label={name}
              enabled={draft.sharing[kind]}
              disabled={
                busy || syncing || step === "ready" || step === "background"
              }
              onChange={(enabled) => flow.setSharing(kind, enabled)}
            />
          </div>
        ))}
      </div>
      {needsChoice && step === "review" && (
        <p className="onboarding-flow__setup-note">
          Choose a destination and repository where required to start syncing.
        </p>
      )}
      {actions(
        () => go("select"),
        syncing ? "Syncing…" : step === "review" ? "Start Syncing" : "Continue",
        () =>
          step === "review"
            ? flow.sync()
            : go(state.background ? "invite" : "background"),
        syncing || needsChoice || (step === "review" && !projects.length),
      )}
      {step === "review" && (
        <Button variant="tertiary" disabled={busy} onClick={flow.defer}>
          Set up later
        </Button>
      )}
    </>
  );
  return (
    <main
      className={`onboarding-flow${step === "discover" || step === "scanning" ? " onboarding-flow--first-discovery" : ""}${progressOpen ? " onboarding-flow--progress-visible" : ""}`}
      data-figma-frame={frameForStep[step]}
      data-tauri-drag-region
    >
      <div className="onboarding-flow__backdrop" aria-hidden="true">
        <img src={onboardingAsset("background.svg")} alt="" />
      </div>
      <aside className="onboarding-flow__sidebar" data-tauri-drag-region>
        <ol aria-label="Onboarding steps">
          {["Add your projects", "Sync projects", "Invite Teammates"].map(
            (label, index) => (
              <li
                key={label}
                aria-current={stage === index + 1 ? "step" : undefined}
              >
                <span>{String(index + 1).padStart(2, "0")}</span>
                <span>{label}</span>
              </li>
            ),
          )}
        </ol>
        <span className="onboarding-flow__avatar">
          <img src={avatar} alt="Your profile photo" width={40} height={40} />
        </span>
      </aside>
      <section
        className={`onboarding-flow__canvas${stage === 1 ? " onboarding-flow__canvas--discovery" : ""}`}
        data-tauri-drag-region
      >
        {githubSetup && repositoryEnabled ? (
          <>
            {header(
              "Connect a repository",
              "Choose an Orka project, then connect your GitHub repository.",
              "project-folder.png",
              true,
            )}
            <RepositoryOnboarding
              state={state}
              refresh={refresh}
              onBack={() => setGithubSetup(false)}
              onComplete={flow.completeProject}
            />
          </>
        ) : (
          <>
            {(step === "discover" ||
              step === "scanning" ||
              step === "select") && (
              <>
                {header(
                  "Add Project",
                  "Orka looks for projects you’ve used with Claude Code and Codex. You’ll choose which ones to connect.",
                  "project-folder.png",
                  true,
                )}
                {step !== "select" ? (
                  <div className="onboarding-flow__discovery-actions">
                    <Button
                      variant="primary"
                      disabled={busy}
                      onClick={flow.find}
                    >
                      <Icon icon={FolderIcon} />
                      Find my projects
                    </Button>
                    <div
                      className="onboarding-flow__source-methods"
                      role="group"
                      aria-label="Choose a project source"
                    >
                      <Button disabled={busy} onClick={() => go("folder")}>
                        Choose a folder instead
                      </Button>
                      {repositoryEnabled && (
                        <Button
                          disabled={busy}
                          onClick={() => setGithubSetup(true)}
                        >
                          Connect a GitHub repository
                        </Button>
                      )}
                    </div>
                    <Button
                      variant="tertiary"
                      disabled={busy || step === "scanning"}
                      onClick={flow.defer}
                    >
                      Set up later
                    </Button>
                  </div>
                ) : (
                  <div className="onboarding-flow__selection">
                    <TextField
                      type="search"
                      aria-label="Search projects"
                      placeholder="Search by project name or folder"
                      value={search}
                      onChange={(event) => setSearch(event.target.value)}
                    />
                    <div className="onboarding-flow__selection-toolbar">
                      <span aria-live="polite">
                        {projects.length} of {draft.projects.length} selected
                      </span>
                      <Button
                        size="sm"
                        disabled={busy || !visiblePaths.length}
                        onClick={() => flow.toggleVisible(visiblePaths)}
                      >
                        {visiblePaths.length > 0 &&
                        visiblePaths.every((path) =>
                          draft.selected.includes(path),
                        )
                          ? query
                            ? "Unselect visible"
                            : "Unselect all"
                          : query
                            ? "Select visible"
                            : "Select all"}
                      </Button>
                    </div>
                    <div className="onboarding-flow__project-list">
                      {visibleProjects.length === 0 && (
                        <p className="onboarding-flow__no-results">
                          No projects match this search.
                        </p>
                      )}
                      {visibleProjects.map((project) => (
                        <label
                          className="onboarding-flow__project"
                          key={project.path}
                        >
                          <input
                            type="checkbox"
                            checked={
                              project.readable !== false &&
                              draft.selected.includes(project.path)
                            }
                            disabled={busy || project.readable === false}
                            onChange={() => flow.toggle(project.path)}
                          />
                          <span className="onboarding-flow__project-details">
                            <strong title={project.repository ?? project.name}>
                              {project.repository ?? project.name}
                            </strong>
                            <small title={project.path}>
                              {project.displayPath}
                            </small>
                          </span>
                          <span className="onboarding-flow__tools">
                            {project.sources.map((tool) => (
                              <span
                                className="onboarding-flow__tool"
                                key={tool}
                              >
                                <img
                                  src={onboardingAsset(`tool-${tool}.png`)}
                                  srcSet={`${onboardingAsset(`tool-${tool}@2x.png`)} 2x`}
                                  width={28}
                                  height={28}
                                  alt={
                                    tool === "claude" ? "Claude Code" : "Codex"
                                  }
                                />
                              </span>
                            ))}
                          </span>
                          {project.readable === false ? (
                            <span>Needs access</span>
                          ) : (
                            <ProjectActivity project={project} now={now} />
                          )}
                        </label>
                      ))}
                    </div>
                    <div className="onboarding-flow__actions">
                      <Button
                        disabled={busy}
                        onClick={() => flow.chooseFolder(true)}
                      >
                        Add more
                      </Button>
                      <Button
                        variant="primary"
                        disabled={busy || !projects.length}
                        onClick={flow.proceed}
                      >
                        Proceed
                        <Icon icon={ArrowRightIcon} />
                      </Button>
                    </div>
                    <Button
                      variant="tertiary"
                      disabled={busy}
                      onClick={flow.defer}
                    >
                      Set up later
                    </Button>
                  </div>
                )}
              </>
            )}
            {syncing && !showProgress && (
              <div
                className="onboarding-flow__recovery onboarding-flow__live-sync"
                data-figma-frame="715:3596"
              >
                <div className="onboarding-flow__copy">
                  <h1 ref={title} tabIndex={-1}>
                    Syncing your projects
                  </h1>
                  <p>You can explore Orka while the remaining projects sync.</p>
                </div>
                <div
                  className="onboarding-flow__sync-status"
                  aria-live="polite"
                >
                  {projects.map((project) => (
                    <div key={project.path}>
                      <strong>{project.name}</strong>
                      <span>
                        {project.status === "synced"
                          ? "Synced"
                          : project.status === "error"
                            ? "Needs attention"
                            : project.status === "scheduled"
                              ? firstSyncLabel(project.syncStartsAt ?? NaN)
                              : project.status
                                ? "Syncing"
                                : "Queued"}
                      </span>
                    </div>
                  ))}
                </div>
                <div className="onboarding-flow__project-progress">
                  <progress
                    aria-label="Projects synced"
                    value={synced}
                    max={projects.length || 1}
                  />
                  <span>
                    {synced} of {projects.length} projects synced
                  </span>
                </div>
                <p className="onboarding-flow__keep-open">
                  Keep Orka open until syncing finishes. You can follow progress
                  in Sync.
                </p>
                <div className="onboarding-flow__recovery-actions">
                  <Button onClick={() => setShowProgress(true)}>
                    View sync progress
                  </Button>
                  <Button
                    variant="primary"
                    disabled={busy}
                    onClick={flow.complete}
                  >
                    Open Orka
                  </Button>
                </div>
              </div>
            )}
            {(step === "review" ||
              (syncing && showProgress) ||
              step === "ready" ||
              step === "background") && (
              <>
                {header(
                  "Sync Project",
                  "Choose what to sync across your selected projects.",
                  "sync-folders.png",
                )}
                <div className="onboarding-flow__sync">{syncChoices}</div>
              </>
            )}
            <RecoveryStep flow={flow} headingRef={title} />
            {step === "invite" && (
              <>
                {header(
                  "Invite teammates",
                  "Create an invite for each teammate you want to add. You can also do this later.",
                  "invite-teammates.png",
                )}
                <div className="onboarding-flow__invitations">
                  {projects
                    .filter((p) =>
                      state.projects.some(
                        (actual) =>
                          actual.id === p.projectId && actual.role === "owner",
                      ),
                    )
                    .map((project) => (
                      <div
                        className="onboarding-flow__invite-row"
                        key={project.path}
                      >
                        <img
                          src={onboardingAsset("invite-folder.svg")}
                          width={16}
                          height={16}
                          alt=""
                        />
                        <span className="onboarding-flow__project-details">
                          <strong>{project.name}</strong>
                          <small title={project.path}>
                            {project.displayPath}
                          </small>
                        </span>
                        <Button
                          size="sm"
                          disabled={busy}
                          title="Invite a teammate by email or joining link"
                          onClick={() => {
                            if (project.projectId)
                              setInviteProject({
                                id: project.projectId,
                                name: project.name,
                              });
                          }}
                        >
                          <Icon icon={UserPlusIcon} size="sm" />
                          Invite teammate
                        </Button>
                      </div>
                    ))}
                  {actions(() => go("ready"), "Open Orka", flow.complete)}
                </div>
              </>
            )}
          </>
        )}
        <div className="onboarding-flow__error">
          <OnboardingError>
            {step === "background" ? "" : error}
          </OnboardingError>
        </div>
      </section>
      <Dialog.Root
        open={progressOpen}
        onOpenChange={(open) => {
          if (!open && step !== "scanning") setShowProgress(false);
        }}
      >
        <Dialog.Portal>
          <Dialog.Overlay className="onboarding-flow__overlay onboarding-flow__overlay--progress" />
          <Dialog.Content
            className={`onboarding-flow__progress-modal${step === "ready" ? " onboarding-flow__progress-modal--complete" : ""}`}
            aria-describedby={undefined}
            onEscapeKeyDown={(event) => {
              if (step === "scanning") event.preventDefault();
            }}
            onPointerDownOutside={(event) => event.preventDefault()}
          >
            {step === "ready" ? (
              <div className="onboarding-flow__success-icon">
                <img
                  src={onboardingAsset("sync-complete.svg")}
                  width={24}
                  height={24}
                  alt=""
                />
              </div>
            ) : (
              <div
                className={`onboarding-flow__loading-blocks${syncing ? " onboarding-flow__loading-blocks--syncing" : ""}`}
                aria-hidden="true"
              >
                <span />
                <span />
                <span />
              </div>
            )}
            <div className="onboarding-flow__progress-content">
              <div
                className={`onboarding-flow__progress-bar${step === "scanning" ? " onboarding-flow__progress-bar--indeterminate" : ""}`}
                role="progressbar"
                aria-label={
                  step === "scanning" ? "Finding projects" : "Syncing projects"
                }
                aria-valuenow={step === "scanning" ? undefined : synced}
                aria-valuemin={0}
                aria-valuemax={
                  step === "scanning" ? undefined : projects.length || 1
                }
              >
                <span
                  style={
                    syncing
                      ? { width: `${(100 * synced) / (projects.length || 1)}%` }
                      : undefined
                  }
                />
              </div>
              <Dialog.Title asChild>
                <h2>
                  {step === "scanning"
                    ? "Fetching your projects"
                    : step === "ready"
                      ? reviewPending
                        ? "Projects connected"
                        : "Sync Complete"
                      : "Syncing your projects"}
                </h2>
              </Dialog.Title>
              {syncing && (
                <p className="onboarding-flow__setup-note" role="status">
                  {syncStage} · {synced} of {projects.length} projects synced
                </p>
              )}
            </div>
            {syncing && (
              <div className="onboarding-flow__progress-actions">
                <Button onClick={() => setShowProgress(false)}>
                  View details
                </Button>
                <Button
                  variant="primary"
                  disabled={busy}
                  onClick={flow.complete}
                >
                  Open Orka
                </Button>
              </div>
            )}
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
      <Dialog.Root
        open={step === "background"}
        onOpenChange={(open) => {
          if (!open) flow.background(false);
        }}
      >
        <Dialog.Portal>
          <Dialog.Overlay className="onboarding-flow__overlay onboarding-flow__overlay--background" />
          <Dialog.Content
            className="onboarding-flow__background-modal"
            onPointerDownOutside={(e) => e.preventDefault()}
            onEscapeKeyDown={(e) => {
              if (busy) e.preventDefault();
            }}
          >
            <img
              className="onboarding-flow__background-illustration"
              src={onboardingAsset("background-sync-illustration@2x.png")}
              width={418}
              height={232}
              alt=""
              aria-hidden="true"
            />
            <div className="onboarding-flow__background-body">
              <div>
                <Dialog.Title>Keep projects synced</Dialog.Title>
                <Dialog.Description>
                  Sync changes even when Orka isn’t open.
                </Dialog.Description>
              </div>
              <div className="onboarding-flow__background-actions">
                <Button
                  variant="primary"
                  disabled={busy}
                  onClick={() => flow.background(true)}
                >
                  Enable background sync
                </Button>
                <Button disabled={busy} onClick={() => flow.background(false)}>
                  Not now
                </Button>
              </div>
              <OnboardingError>{error}</OnboardingError>
            </div>
          </Dialog.Content>
        </Dialog.Portal>
      </Dialog.Root>
      {step === "invite" && inviteProject && (
        <ProjectInviteDialog
          key={`${state.user}:${state.config?.apiUrl}:${inviteProject.id}`}
          projectId={inviteProject.id}
          projectName={inviteProject.name}
          knowledgeRoles={state.projects.some(
            (project) =>
              project.id === inviteProject.id && project.knowledgeRoles,
          )}
          onClose={() => setInviteProject(null)}
        />
      )}
    </main>
  );
}

/** How much and how recently someone worked here, from their coding history. */
function ProjectActivity({
  project,
  now,
}: {
  project: DiscoveredProject;
  now: Date;
}) {
  const sessions = project.sessions ?? 0;
  const lastActive = activityTime(project.lastActiveAt);
  const exactCount = project.sessionsPartial === false;
  if (!sessions && !lastActive) return null;
  return (
    <span className="onboarding-flow__activity">
      {sessions > 0 && (
        <span>
          {sessions}
          {exactCount ? "" : "+"}{" "}
          {sessions === 1 && exactCount ? "session" : "sessions"}
        </span>
      )}
      {lastActive > 0 && (
        <UpdatedTime
          value={new Date(lastActive).toISOString()}
          now={now}
          label="Last active"
        />
      )}
    </span>
  );
}
