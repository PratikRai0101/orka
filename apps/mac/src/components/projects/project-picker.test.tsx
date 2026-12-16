// @vitest-environment jsdom
import { cleanup, fireEvent, render, screen } from "@testing-library/react";
import { afterEach, expect, test, vi } from "vitest";
import type { DiscoveredProject } from "./project-discovery-types.js";
import { ProjectPicker } from "./project-picker.js";
import { partitionDiscoveredProjects } from "./use-project-discovery.js";

afterEach(() => {
  cleanup();
});

const NOW = 1_760_000_000_000;
const DAY = 86_400_000;

function makeProject(
  overrides: Partial<DiscoveredProject> & { path: string; name: string },
): DiscoveredProject {
  return {
    displayPath: overrides.path,
    sources: ["codex"],
    readable: true,
    lastActiveAt: NOW - DAY,
    sessions: 1,
    ...overrides,
  };
}

test("partitionDiscoveredProjects leads with recent non-Git projects and searches across all discovered", () => {
  const recentPlain = makeProject({
    path: "/Users/dev/notes",
    name: "notes",
    isGit: false,
    sessions: 1,
    lastActiveAt: NOW - DAY,
  });
  const olderProject = makeProject({
    path: "/Users/dev/archive-site",
    name: "archive-site",
    lastActiveAt: NOW - 60 * DAY,
  });
  const weakDownloads = makeProject({
    path: "/Users/dev/Downloads/tmp-unzip",
    name: "tmp-unzip",
    weakSignal: true,
    lastActiveAt: NOW - 1_000,
  });

  const recentView = partitionDiscoveredProjects(
    [recentPlain, weakDownloads, olderProject],
    "",
    false,
    NOW,
  );
  expect(recentView.visible.map((p) => p.name)).toEqual(["notes"]);
  expect(recentView.hiddenCount).toBe(2);

  const searchView = partitionDiscoveredProjects(
    [recentPlain, weakDownloads, olderProject],
    "archive",
    false,
    NOW,
  );
  expect(searchView.visible.map((p) => p.name)).toEqual(["archive-site"]);
  expect(searchView.searching).toBe(true);

  const allView = partitionDiscoveredProjects(
    [recentPlain, weakDownloads, olderProject],
    "",
    true,
    NOW,
  );
  expect(allView.visible.map((p) => p.name)).toEqual([
    "notes",
    "tmp-unzip",
    "archive-site",
  ]);
});

test("ProjectPicker renders Recent Projects, All discovered, Browse folders, Connect GitHub, and incomplete notice", () => {
  const onToggle = vi.fn();
  const onRescan = vi.fn();
  const onBrowse = vi.fn();
  const onGitHub = vi.fn();
  const now = Date.now();
  const projects: DiscoveredProject[] = [
    makeProject({
      path: "/Users/dev/orka",
      name: "orka",
      sources: ["claude", "pi"],
      lastActiveAt: now - 3_600_000,
      matchHint: "remote",
    }),
    makeProject({
      path: "/Users/dev/connected-app",
      name: "connected-app",
      alreadyConnected: true,
      connectedProjectName: "Core",
      lastActiveAt: now - 7_200_000,
    }),
    makeProject({
      path: "/Users/dev/old-workspace",
      name: "old-workspace",
      lastActiveAt: now - 90 * DAY,
    }),
  ];

  render(
    <ProjectPicker
      projects={projects}
      selected={[]}
      onToggle={onToggle}
      incomplete
      onRescan={onRescan}
      onBrowseFolders={onBrowse}
      onConnectGitHub={onGitHub}
      disableConnected
    />,
  );

  expect(screen.getByText("Recent projects")).toBeTruthy();
  expect(screen.getByText("Suggested match")).toBeTruthy();
  expect(screen.getByText("Connected to Core")).toBeTruthy();
  expect(screen.getByText("Some history couldn’t be scanned.")).toBeTruthy();
  expect(screen.queryByText("old-workspace")).toBeNull();

  // Connected folder checkbox is disabled when disableConnected is set.
  const checkboxes = screen.getAllByRole("checkbox");
  expect(checkboxes[1]?.getAttribute("aria-disabled")).toBe("true");

  fireEvent.click(screen.getByRole("button", { name: "All discovered (3)" }));
  expect(screen.getByText("old-workspace")).toBeTruthy();

  fireEvent.click(screen.getByRole("button", { name: "Rescan" }));
  fireEvent.click(screen.getByRole("button", { name: "Browse folders" }));
  fireEvent.click(screen.getByRole("button", { name: "Connect GitHub" }));
  expect(onRescan).toHaveBeenCalledTimes(1);
  expect(onBrowse).toHaveBeenCalledTimes(1);
  expect(onGitHub).toHaveBeenCalledTimes(1);
});

test("a selected folder can be removed when discovery finds it is connected", () => {
  const project = makeProject({
    path: "/Users/dev/Work/connected",
    name: "connected",
    alreadyConnected: true,
  });
  const onToggle = vi.fn();
  render(
    <ProjectPicker
      projects={[project]}
      selected={[project.path]}
      onToggle={onToggle}
      disableConnected
    />,
  );
  const choice = screen.getByRole<HTMLInputElement>("checkbox", {
    name: /connected/,
  });
  expect(choice.checked).toBe(true);
  expect(choice.disabled).toBe(false);
  fireEvent.click(choice);
  expect(onToggle).toHaveBeenCalledWith(project.path, project);
});

test("a selected folder remains removable when rescan omits it", () => {
  const path = "/Users/dev/Work/selected-folder";
  const onToggle = vi.fn();
  render(<ProjectPicker projects={[]} selected={[path]} onToggle={onToggle} />);
  const choice = screen.getByRole<HTMLInputElement>("checkbox", {
    name: /selected-folder/,
  });
  expect(choice.checked).toBe(true);
  fireEvent.click(choice);
  expect(onToggle).toHaveBeenCalledWith(
    path,
    expect.objectContaining({ path }),
  );
});
