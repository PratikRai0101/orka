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
import type { Snapshot } from "../../types.js";
import {
  destinationCandidates,
  readableSelection,
  promptActivity,
  promptSet,
  promptWorked,
  syncState,
} from "./model.js";
import { useOnboarding } from "./use-onboarding.js";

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
  return (
    <>
      {currentScreen(state, flow)}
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
      "scanning",
      "empty",
      "access-error",
      "partial-access",
      "select",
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
  if (at === "invite")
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
  const project =
    set === "c"
      ? readableSelection(flow.draft).find(
          (project) => project.status !== "skipped",
        )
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
  const { draft } = flow;
  const projects = readableSelection(draft).flatMap(
    ({ projectId, name, path }) =>
      projectId ? [{ id: projectId, name, path }] : [],
  );
  const [first] = projects;
  const only =
    first && projects.every(({ id }) => id === first.id) ? first : undefined;
  const match = only && draft.matches?.[only.path];
  const singleProjectName = only
    ? (state.projects.find(({ id }) => id === only.id)?.name ??
      destinationCandidates(draft, only.path).find(({ id }) => id === only.id)
        ?.name ??
      (match?.connectedId === only.id ? match.connectedName : undefined) ??
      only.name)
    : undefined;
  const invites = useInvites(
    { user: state.user, service: state.config?.apiUrl },
    only ? [only] : projects,
  );
  return (
    <InviteStep
      projects={projects}
      singleProjectName={singleProjectName}
      choice={invites.choice}
      destination={invites.destination}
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
