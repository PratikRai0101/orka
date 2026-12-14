import { useEffect, useRef } from "react";
import { productActionOrHold } from "./desktop-usage.js";
import type {
  OnboardingChoice,
  OnboardingChoiceValue,
  OnboardingControl,
  OnboardingDetail,
  OnboardingScreen,
  OnboardingToastKind,
} from "./onboarding-vocabulary.js";

export type OnboardingPath = "team" | "solo" | "invited";
export type OnboardingProjectOrigin = "created" | "scanned" | "mixed" | "none";
export type OnboardingPromptSet = "a" | "b" | "c" | "d" | "none";

export const countBucket = (count: number) =>
  count <= 0 ? "zero" : count === 1 ? "one" : "several";

export function timeBucket(milliseconds: number) {
  const seconds = milliseconds / 1000;
  if (seconds < 10) return "under_10s";
  if (seconds < 30) return "under_30s";
  if (seconds < 60) return "under_1m";
  if (seconds < 180) return "under_3m";
  if (seconds < 600) return "under_10m";
  return "over_10m";
}

export const onboardingEvents = {
  control(
    step: OnboardingScreen,
    control: OnboardingControl,
    detail: OnboardingDetail = "none",
  ) {
    productActionOrHold()("onboarding_control_used", step, control, detail);
  },
  toast(step: OnboardingScreen, kind: OnboardingToastKind) {
    productActionOrHold()("onboarding_toast_shown", step, kind);
  },
  choice(choice: OnboardingChoice, value: OnboardingChoiceValue) {
    productActionOrHold()("onboarding_choice_made", choice, value);
  },
  finished(
    path: OnboardingPath,
    project: OnboardingProjectOrigin,
    promptSet: OnboardingPromptSet,
  ) {
    productActionOrHold()("onboarding_finished", path, project, promptSet);
  },
};

type StepEnd = "onboarding_step_completed" | "onboarding_step_skipped";
type OpenStep = { step: OnboardingScreen; at: number };

function endStep(current: OpenStep, event: StepEnd) {
  productActionOrHold()(
    event,
    current.step,
    timeBucket(Date.now() - current.at),
  );
}

export function useOnboardingStep(step: OnboardingScreen) {
  const open = useRef<OpenStep | null>(null);
  const leaving = useRef(false);
  useEffect(() => {
    open.current = { step, at: Date.now() };
    productActionOrHold()("onboarding_step_shown", step);
    return () => {
      const current = open.current;
      open.current = null;
      if (current && leaving.current)
        endStep(current, "onboarding_step_completed");
      leaving.current = false;
    };
  }, [step]);
  const close = (event: StepEnd) => {
    const current = open.current;
    if (!current) return;
    open.current = null;
    endStep(current, event);
  };
  return {
    completed: () => close("onboarding_step_completed"),
    skipped: () => close("onboarding_step_skipped"),
    completeOnLeave: () => {
      leaving.current = true;
    },
    stay: () => {
      leaving.current = false;
    },
  };
}
