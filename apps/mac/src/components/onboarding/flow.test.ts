import { expect, test } from "vitest";
import {
  dotFor,
  flowOrder,
  nextStep,
  previousStep,
  resumeStep,
} from "./flow.js";

test("a team account walks every step in order", () => {
  expect(flowOrder({ setup: "team" })).toEqual([
    "profile",
    "setup",
    "projects",
    "sharing",
    "agents",
    "prompt",
    "invite",
    "welcome",
  ]);
});

test("just for me skips Invite team and nothing else", () => {
  expect(flowOrder({ setup: "solo" })).toEqual([
    "profile",
    "setup",
    "projects",
    "sharing",
    "agents",
    "prompt",
    "welcome",
  ]);
  expect(nextStep("prompt", { setup: "solo" })).toBe("welcome");
});

test("joining from an invite goes from Setup choice to Connect agents", () => {
  const path = { setup: "team", joined: true } as const;
  expect(nextStep("setup", path)).toBe("agents");
  expect(previousStep("agents", path)).toBe("setup");
  expect(flowOrder(path)).not.toContain("invite");
});

test("skipping Connect agents skips Try a prompt", () => {
  expect(nextStep("agents", { setup: "team", agentsSkipped: true })).toBe(
    "invite",
  );
  expect(nextStep("agents", { setup: "solo", agentsSkipped: true })).toBe(
    "welcome",
  );
});

test("back returns to the step before, and the first step has none", () => {
  expect(previousStep("sharing", { setup: "team" })).toBe("projects");
  expect(previousStep("profile", {})).toBeNull();
  expect(nextStep("welcome", {})).toBeNull();
});

test("reopening resumes at the saved step", () => {
  expect(resumeStep("sharing", { setup: "team" })).toBe("sharing");
  expect(resumeStep(undefined, {})).toBe("profile");
});

test("a draft saved by the old flow reopens on the step that replaced it", () => {
  expect(resumeStep("select", {})).toBe("projects");
  expect(resumeStep("review", {})).toBe("sharing");
  expect(resumeStep("sync-error", {})).toBe("agents");
});

test("a step the path dropped resumes at the next one it keeps", () => {
  expect(resumeStep("invite", { setup: "solo" })).toBe("welcome");
  expect(resumeStep("projects", { joined: true })).toBe("agents");
});

test("the header dot follows the part of setup", () => {
  expect(dotFor("profile")).toBe(1);
  expect(dotFor("sharing")).toBe(2);
  expect(dotFor("invite")).toBe(3);
  expect(dotFor("welcome")).toBeUndefined();
});
