import type { OnboardingDot } from "../ui/onboarding/shell.js";
import type { OnboardingStep } from "./model.js";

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

const legacy: Partial<Record<OnboardingStep, FlowStep>> = {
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
  "finish-setup": "invite",
  claude: "agents",
  codex: "agents",
};

export function resumeStep(
  saved: OnboardingStep | undefined,
  path: FlowPath,
): FlowStep {
  const step: FlowStep = isFlowStep(saved)
    ? saved
    : ((saved && legacy[saved]) ?? "profile");
  const order = flowOrder(path);
  if (order.includes(step)) return step;
  const later = flowSteps
    .slice(flowSteps.indexOf(step))
    .find((candidate) => order.includes(candidate));
  return later ?? "welcome";
}
