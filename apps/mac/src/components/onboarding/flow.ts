import type { OnboardingDot } from "../ui/onboarding/shell.js";
import {
  destinationCandidates,
  initialDraft,
  readableSelection,
  type OnboardingDraft,
  type OnboardingStep,
  type SavedDraft,
  type ShareChoice,
} from "./model.js";

export const flowSteps = [
  "profile",
  "setup",
  "projects",
  "sharing",
  "agents",
  "prompt",
  "invite",
  "welcome",
] as const;
export type FlowStep = (typeof flowSteps)[number];

export interface FlowPath {
  setup?: "team" | "solo";
  joined?: boolean;
  agentsSkipped?: boolean;
}

export function isFlowStep(step: string | undefined): step is FlowStep {
  return (flowSteps as readonly string[]).includes(step ?? "");
}

export function flowOrder(path: FlowPath): FlowStep[] {
  return flowSteps.filter((step) => {
    if (path.joined && (step === "projects" || step === "sharing"))
      return false;
    if (step === "prompt") return !path.agentsSkipped;
    if (step === "invite") return !path.joined && path.setup !== "solo";
    return true;
  });
}

export function nextStep(step: FlowStep, path: FlowPath): FlowStep | null {
  const order = flowOrder(path);
  return order[order.indexOf(step) + 1] ?? null;
}

export function previousStep(step: FlowStep, path: FlowPath): FlowStep | null {
  const order = flowOrder(path);
  const index = order.indexOf(step);
  return index > 0 ? order[index - 1] : null;
}

const dots: Record<FlowStep, OnboardingDot | undefined> = {
  profile: 1,
  setup: 1,
  projects: 2,
  sharing: 2,
  agents: 3,
  prompt: 3,
  invite: 3,
  welcome: undefined,
};
export const dotFor = (step: FlowStep) => dots[step];

const savedSteps: Record<string, FlowStep> = {
  location: "profile",
  discover: "projects",
  scanning: "projects",
  empty: "projects",
  "access-error": "projects",
  folder: "projects",
  "partial-access": "projects",
  select: "projects",
  review: "sharing",
  syncing: "agents",
  retrying: "agents",
  ready: "agents",
  offline: "agents",
  "sync-error": "agents",
  background: "agents",
  "background-off": "agents",
  claude: "agents",
  codex: "agents",
  "finish-setup": "invite",
};

const projectSteps: Record<string, OnboardingStep> = {
  scanning: "discover",
  folder: "discover",
  projects: "select",
};

const keptSteps: ReadonlySet<string> = new Set([
  "profile",
  "setup",
  "discover",
  "empty",
  "access-error",
  "partial-access",
  "select",
  "sharing",
]);

const syncSteps: ReadonlySet<string> = new Set([
  "syncing",
  "retrying",
  "ready",
  "offline",
  "sync-error",
]);

export function resumeStep(
  saved: string | undefined,
  path: FlowPath,
): FlowStep {
  const step: FlowStep = isFlowStep(saved)
    ? saved
    : ((saved ? savedSteps[saved] : undefined) ?? "profile");
  const order = flowOrder(path);
  if (order.includes(step)) return step;
  const later = flowSteps
    .slice(flowSteps.indexOf(step))
    .find((candidate) => order.includes(candidate));
  return later ?? "welcome";
}

function sharedBefore(draft: OnboardingDraft): ShareChoice {
  if (draft.share) return draft.share;
  const kind = (on: boolean | undefined) => ({
    on: on === true,
    to: "team" as const,
  });
  return {
    session: kind(draft.sharing.session),
    skill: kind(draft.sharing.skill),
    memory: kind(draft.sharing.memory),
  };
}

function chosenDestinations(draft: OnboardingDraft) {
  const choices = { ...draft.choices };
  for (const { path } of readableSelection(draft)) {
    if (choices[path]) continue;
    const match = draft.matches?.[path];
    const suggested = destinationCandidates(draft, path).some(
      (project) => project.id === match?.suggestedId,
    )
      ? match?.suggestedId
      : undefined;
    choices[path] = match?.connectedId ?? suggested ?? "new";
  }
  return choices;
}

export function resumedDraft(saved?: SavedDraft | null): OnboardingDraft {
  const draft: OnboardingDraft = {
    ...initialDraft,
    ...saved,
    step: (saved?.step ?? initialDraft.step) as OnboardingStep,
  };
  if (draft.at || keptSteps.has(draft.step)) return draft;
  const step = resumeStep(saved?.step, {
    setup: draft.setup,
    joined: Boolean(draft.joinedProjectId),
    agentsSkipped: draft.agentsSkipped,
  });
  if (step === "profile" || step === "setup") return { ...draft, step };
  if (step === "projects")
    return { ...draft, step: projectSteps[draft.step] ?? "discover" };
  if (step === "sharing")
    return {
      ...draft,
      step: "sharing",
      share: sharedBefore(draft),
      choices: chosenDestinations(draft),
    };
  return {
    ...draft,
    at: step,
    step: syncSteps.has(draft.step) ? draft.step : "ready",
    share: sharedBefore(draft),
  };
}
