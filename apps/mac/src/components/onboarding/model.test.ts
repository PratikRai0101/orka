import { expect, test } from "bun:test";
import {
  defaultShare,
  initialDraft,
  lastActive,
  nothingShared,
  promptSet,
  promptWorked,
  syncState,
  projectLine,
  shareFor,
  type DiscoveredProject,
  type OnboardingDraft,
} from "./model.js";

const now = new Date(2026, 11, 9, 12, 0, 0);
const before = (minutes: number) => now.getTime() - minutes * 60_000;
const project = (extra: Partial<DiscoveredProject>): DiscoveredProject => ({
  path: "/Users/alex/Developer/acme-web",
  displayPath: "~/Developer/acme-web",
  name: "acme-web",
  sources: ["claude"],
  ...extra,
});

test("recent activity reads in minutes, hours, days, then as a date", () => {
  expect(lastActive(undefined, now)).toBe("");
  expect(lastActive(Number.MAX_VALUE, now)).toBe("");
  expect(lastActive(before(0.5), now)).toBe("Just now");
  expect(lastActive(before(-5), now)).toBe("Just now");
  expect(lastActive(before(20), now)).toBe("20m ago");
  expect(lastActive(before(119), now)).toBe("1h ago");
  expect(lastActive(before(11 * 60), now)).toBe("11h ago");
  expect(lastActive(before(13 * 60), now)).toBe("13h ago");
  expect(lastActive(before(26 * 60), now)).toBe("Yesterday");
  expect(lastActive(before(35 * 60), now)).toBe("Yesterday");
  expect(lastActive(before(47 * 60), now)).toBe("2d ago");
  expect(lastActive(before(3 * 24 * 60), now)).toBe("3d ago");
  expect(lastActive(before(6 * 24 * 60 + 60), now)).toBe("6d ago");
  expect(lastActive(before(7 * 24 * 60), now)).toBe("Dec 2");
  expect(lastActive(new Date(2025, 10, 28).getTime(), now)).toBe(
    "Nov 28, 2025",
  );
});

test("a project line says only what is known about it", () => {
  expect(
    projectLine(
      project({
        sessions: 48,
        sessionsPartial: false,
        lastActiveAt: before(20),
      }),
      now,
    ),
  ).toBe("~/Developer/acme-web · 48 sessions · 20m ago");
  expect(
    projectLine(project({ sessions: 1, sessionsPartial: false }), now),
  ).toBe("~/Developer/acme-web · 1 session");
  expect(projectLine(project({ sessions: 1 }), now)).toBe(
    "~/Developer/acme-web · 1+ sessions",
  );
  expect(
    projectLine(project({ sessions: 200, sessionsPartial: true }), now),
  ).toBe("~/Developer/acme-web · 200+ sessions");
  expect(projectLine(project({}), now)).toBe("~/Developer/acme-web");
  expect(projectLine(project({ created: true, sessions: 3 }), now)).toBe(
    "~/Developer/acme-web · New folder",
  );
  expect(
    projectLine(
      project({ readable: false, created: true, lastActiveAt: before(5) }),
      now,
    ),
  ).toBe("~/Developer/acme-web · Needs access");
});

test("sharing starts from what the account can use", () => {
  const all = (to: "private" | "team") => ({
    session: { on: true, to },
    skill: { on: true, to },
    memory: { on: true, to },
  });
  expect(defaultShare({ setup: "team" })).toEqual({
    ...all("team"),
    session: { on: true, to: "private" },
  });
  expect(defaultShare({ setup: "solo" })).toEqual(all("private"));
  expect(defaultShare({ setup: "solo", privateCloud: false })).toEqual(
    all("team"),
  );
});

test("nothing is shared only when every type is off everywhere it applies", () => {
  const draft = {
    ...initialDraft,
    share: {
      session: { on: false, to: "private" },
      skill: { on: false, to: "team" },
      memory: { on: false, to: "team" },
    },
  } as OnboardingDraft;
  expect(nothingShared(draft, ["/a", "/b"])).toBe(true);
  const each = {
    ...draft,
    perProject: true,
    shareEach: {
      "/b": { ...draft.share!, skill: { on: true, to: "private" as const } },
    },
  };
  expect(nothingShared(each, ["/a", "/b"])).toBe(false);
  expect(nothingShared(each, ["/a"])).toBe(true);
  expect(shareFor(each, "/b").skill.on).toBe(true);
  expect(shareFor({ ...each, perProject: false }, "/b").skill.on).toBe(false);
});

test("the sync pill follows the job once sharing is set, and a finished job with a problem needs attention", () => {
  const project = { path: "/a", name: "a" } as OnboardingDraft["projects"][0];
  const at = (step: OnboardingDraft["step"], extra = {}) =>
    syncState({
      step,
      at: "agents",
      selected: ["/a"],
      projects: [{ ...project, ...extra }],
    });
  expect(
    syncState({ step: "syncing", selected: ["/a"], projects: [project] }),
  ).toBeNull();
  expect(at("syncing")).toBe("syncing");
  expect(at("retrying")).toBe("syncing");
  expect(at("offline")).toBe("offline");
  expect(at("sync-error")).toBe("attention");
  expect(at("ready")).toBe("synced");
  expect(at("ready", { status: "error" })).toBe("attention");
  expect(at("ready", { issues: [{ error: "kept" }] })).toBe("attention");
  expect(
    syncState({
      step: "ready",
      at: "agents",
      selected: [],
      projects: [{ ...project, status: "error" }],
    }),
  ).toBe("synced");
});

test("the prompt set follows the path taken, and the later rule wins", () => {
  const made = (name: string, created = false) =>
    project({ path: `/work/${name}`, name, created });
  const off = { on: false, to: "team" as const };
  const draft = (change: Partial<OnboardingDraft>): OnboardingDraft => ({
    ...initialDraft,
    setup: "team",
    projects: [made("web"), made("api", true)],
    selected: ["/work/web"],
    ...change,
  });
  expect(promptSet(draft({}))).toBe("a");
  expect(promptSet(draft({ setup: "solo" }))).toBe("b");
  expect(
    promptSet(draft({ setup: undefined, joinedProjectId: "p", selected: [] })),
  ).toBe("a");
  expect(promptSet(draft({ selected: ["/work/api"] }))).toBe("c");
  expect(promptSet(draft({ selected: ["/work/web", "/work/api"] }))).toBe("a");
  expect(
    promptSet(
      draft({
        setup: "solo",
        selected: ["/work/api"],
        share: { session: off, skill: off, memory: off },
      }),
    ),
  ).toBe("d");
  expect(promptWorked("a", { call: true, read: false, write: true })).toBe(
    false,
  );
  expect(promptWorked("b", { call: true, read: true, write: false })).toBe(
    true,
  );
  expect(promptWorked("c", { call: true, read: true, write: false })).toBe(
    false,
  );
  expect(promptWorked("c", { call: true, read: false, write: true })).toBe(
    true,
  );
  expect(promptWorked("d", { call: true, read: false, write: false })).toBe(
    true,
  );
});
