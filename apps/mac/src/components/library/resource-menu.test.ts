import { describe, expect, it } from "vitest";
import type { Project, ProjectResource, Snapshot } from "../../types.js";
import { canDeleteSharedResource } from "./resource-menu.js";

const project = {
  id: "project",
  name: "Project",
  role: "owner",
  governed: false,
} as Project;
const state = { user: "user" } as Snapshot;

const shared = (
  kind: "plan" | "session",
  source: ProjectResource["source"],
  owner: string,
  localChanges?: true,
) =>
  ({
    resourceId: `${kind}-${source}`,
    projectId: project.id,
    kind,
    source,
    logicalPath: `${source}/plans/${kind}.md`,
    title: `${source} ${kind}`,
    files: [],
    deleted: false,
    hash: "hash",
    revision: 2,
    owner,
    updatedBy: owner,
    updatedAt: "2026-12-09T10:00:00Z",
    localChanges,
  }) as ProjectResource;

const assistants = ["pi", "opencode", "antigravity"] as const;

describe("canDeleteSharedResource", () => {
  it("lets local changes block deleting a teammate's plan from any assistant", () => {
    for (const source of ["claude", "codex", ...assistants] as const) {
      expect(
        canDeleteSharedResource(shared("plan", source, "mira"), project, state),
      ).toBe(true);
      expect(
        canDeleteSharedResource(
          shared("plan", source, "mira", true),
          project,
          state,
        ),
      ).toBe(false);
    }
  });

  it("keeps snapshot sessions deletable while their live copy has changed", () => {
    for (const source of assistants)
      expect(
        canDeleteSharedResource(
          shared("session", source, "user", true),
          project,
          state,
        ),
      ).toBe(true);
    expect(
      canDeleteSharedResource(
        shared("session", "claude", "user", true),
        project,
        state,
      ),
    ).toBe(false);
  });
});
