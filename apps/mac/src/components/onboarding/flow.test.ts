import { expect, test } from "vitest";
import {
  dotFor,
  flowOrder,
  nextStep,
  previousStep,
  resumeStep,
  resumedDraft,
} from "./flow.js";
import type { OnboardingDraft, SavedDraft } from "./model.js";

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

const web = "/Users/alex/Developer/acme-web";
const api = "/Users/alex/Developer/acme-api";
const older = (step: string | undefined, extra: SavedDraft = {}) =>
  resumedDraft({
    step,
    projects: [
      {
        path: web,
        displayPath: "~/Developer/acme-web",
        name: "acme-web",
        sources: ["claude"],
      },
      {
        path: api,
        displayPath: "~/Developer/acme-api",
        name: "acme-api",
        sources: ["codex"],
      },
    ],
    selected: [web, api],
    folder: "",
    sharing: {
      session: false,
      skill: true,
      memory: true,
      plan: true,
    },
    ...extra,
  });
const place = (draft: OnboardingDraft) => [draft.step, draft.at ?? null];

test("every step an older build saved opens on the step that replaced it", () => {
  const opens: [string | undefined, string, string | null][] = [
    [undefined, "profile", null],
    ["location", "profile", null],
    ["profile", "profile", null],
    ["setup", "setup", null],
    ["discover", "discover", null],
    ["scanning", "discover", null],
    ["folder", "discover", null],
    ["empty", "empty", null],
    ["access-error", "access-error", null],
    ["partial-access", "partial-access", null],
    ["select", "select", null],
    ["projects", "select", null],
    ["review", "sharing", null],
    ["sharing", "sharing", null],
    ["syncing", "syncing", "agents"],
    ["retrying", "retrying", "agents"],
    ["ready", "ready", "agents"],
    ["offline", "offline", "agents"],
    ["sync-error", "sync-error", "agents"],
    ["background", "ready", "agents"],
    ["background-off", "ready", "agents"],
    ["claude", "ready", "agents"],
    ["codex", "ready", "agents"],
    ["agents", "ready", "agents"],
    ["prompt", "ready", "prompt"],
    ["invite", "ready", "invite"],
    ["finish-setup", "ready", "invite"],
    ["welcome", "ready", "welcome"],
    ["methods", "profile", null],
    ["server-check", "profile", null],
    ["server-error", "profile", null],
    ["github", "profile", null],
    ["email", "profile", null],
    ["auth-error", "profile", null],
    ["email-code", "profile", null],
    ["no-such-step", "profile", null],
  ];
  for (const [saved, step, at] of opens)
    expect([saved, ...place(older(saved))]).toEqual([saved, step, at]);
  expect(place(resumedDraft(null))).toEqual(["profile", null]);
});

test("an older setup keeps its chosen projects and what it shared", () => {
  for (const step of ["select", "review", "syncing", "background", "invite"]) {
    const draft = older(step);
    expect(draft.projects.map((project) => project.path)).toEqual([web, api]);
    expect(draft.selected).toEqual([web, api]);
  }
  const shared = {
    session: { on: false, to: "team" },
    skill: { on: true, to: "team" },
    memory: { on: true, to: "team" },
  };
  expect(older("review").share).toEqual(shared);
  expect(older("syncing").share).toEqual(shared);
  expect(older("invite").share).toEqual(shared);
  const chosen = older("review", {
    share: {
      session: { on: true, to: "private" },
      skill: { on: false, to: "team" },
      memory: { on: true, to: "team" },
    },
  });
  expect(chosen.share?.session).toEqual({ on: true, to: "private" });
});

test("an older review sends every folder somewhere, as Select what to share does", () => {
  const draft = older("review", {
    catalog: [{ id: "acme", name: "acme-web", role: "owner" }],
    matches: {
      [web]: {
        suggestedId: "acme",
        projects: [{ id: "acme", name: "acme-web", role: "owner" }],
      },
      [api]: { suggestedId: "gone" },
    },
    choices: { [api]: "" },
  });
  expect(draft.choices).toEqual({ [web]: "acme", [api]: "new" });
  const connected = older("review", {
    matches: { [web]: { connectedId: "joined" } },
    choices: { [api]: "acme" },
  });
  expect(connected.choices).toEqual({ [web]: "joined", [api]: "acme" });
});

test("a setup saved by this build is left where it was", () => {
  const saved = older("offline", { at: "prompt", agentsSkipped: false });
  expect(place(saved)).toEqual(["offline", "prompt"]);
  expect(saved.share).toBeUndefined();
  for (const step of ["select", "sharing", "partial-access"]) {
    const kept = older(step, { choices: {} });
    expect(place(kept)).toEqual([step, null]);
    expect(kept.share).toBeUndefined();
    expect(kept.choices).toEqual({});
  }
});

test("an older setup on a path without Invite team goes to the next step it keeps", () => {
  expect(place(older("invite", { setup: "solo" }))).toEqual([
    "ready",
    "welcome",
  ]);
  expect(place(older("review", { joinedProjectId: "acme" }))).toEqual([
    "ready",
    "agents",
  ]);
});
