import { expect, test } from "bun:test";
import { lastActive, projectLine, type DiscoveredProject } from "./model.js";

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
