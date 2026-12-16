import { AxeBuilder } from "@axe-core/playwright";
import { expect, test, type Page } from "./support/test.js";

type Call = { command: string; args: Record<string, unknown> };

async function setupDiscoveryApp(
  page: Page,
  options: {
    hasExistingProject?: boolean;
    incomplete?: boolean;
    discoveryFails?: boolean;
    browseFails?: boolean;
    browseDuplicates?: boolean;
    compactResults?: "recent" | "connected";
  } = {},
) {
  await page.addInitScript(
    ({
      hasExistingProject,
      incomplete,
      discoveryFails,
      browseFails,
      browseDuplicates,
      compactResults,
    }) => {
      const calls: Call[] = [];
      const now = Date.now();
      const day = 86_400_000;
      const discovered = [
        {
          name: "client-notes",
          path: "/Users/dev/Work/client-notes",
          displayPath: "~/Work/client-notes",
          sources: ["codex"],
          lastActiveAt: now - day,
          sessions: 1,
          readable: true,
          alreadyConnected: false,
          isGit: false,
        },
        {
          name: "orka",
          path: "/Users/dev/Work/orka",
          displayPath: "~/Work/orka",
          repository: "quaylabshq/orka",
          sources: ["claude", "pi"],
          lastActiveAt: now - 3 * day,
          sessions: 12,
          worktrees: 2,
          readable: true,
          alreadyConnected: false,
          isGit: true,
          matchHint: hasExistingProject ? "remote" : undefined,
        },
        {
          name: "legacy-archive",
          path: "/Users/dev/Work/legacy-archive",
          displayPath: "~/Work/legacy-archive",
          sources: ["claude"],
          lastActiveAt: now - 90 * day,
          sessions: 1,
          readable: true,
          alreadyConnected: false,
          isGit: false,
        },
        {
          name: "tmp-download",
          path: "/Users/dev/Downloads/tmp-download",
          displayPath: "~/Downloads/tmp-download",
          sources: ["codex"],
          lastActiveAt: now - 1_000,
          sessions: 1,
          readable: true,
          alreadyConnected: false,
          weakSignal: true,
          isGit: false,
        },
      ];
      if (compactResults) {
        discovered.splice(
          0,
          discovered.length,
          ...Array.from({ length: 8 }, (_, index) => ({
            name: `workspace-${index}`,
            path: `/Users/dev/Work/workspace-${index}`,
            displayPath: `~/Work/workspace-${index}`,
            sources: ["codex"],
            lastActiveAt: now - day,
            sessions: 1,
            readable: true,
            alreadyConnected: compactResults === "connected",
            isGit: true,
          })),
        );
      }
      const duplicate = "/Users/dev/Work/connected-folder";
      if (browseDuplicates) {
        discovered.push({
          name: "connected-folder",
          path: duplicate,
          displayPath: "~/Work/connected-folder",
          sources: ["codex"],
          lastActiveAt: now - day,
          sessions: 1,
          readable: true,
          alreadyConnected: true,
          isGit: true,
        });
      }
      let duplicateOnly = browseDuplicates;
      let created: { id: string; name: string; paths: string[] } | null = null;
      let connectedPaths: string[] = [];
      let failDiscovery = discoveryFails;
      let failBrowse = browseFails;

      Object.assign(window, {
        discoveryCalls: calls,
        isTauri: true,
        __TAURI_INTERNALS__: {
          transformCallback: () => 1,
          unregisterCallback: () => {},
          invoke: async (
            command: string,
            args: Record<string, unknown> = {},
          ) => {
            if (command === "snapshot") {
              const projects = [];
              if (hasExistingProject) {
                projects.push({
                  id: "existing",
                  name: "Orka",
                  role: "owner",
                  sources: connectedPaths.map((path, index) => ({
                    id: `src-${index}`,
                    name: path.split("/").pop(),
                    path,
                  })),
                });
              }
              if (created) {
                projects.push({
                  id: created.id,
                  name: created.name,
                  role: "owner",
                  sources: created.paths.map((path, index) => ({
                    id: `created-src-${index}`,
                    name: path.split("/").pop(),
                    path,
                  })),
                });
              }
              return {
                user: "user",
                config: { apiUrl: "https://test.orka", syncMinutes: 15 },
                projects,
                resources: [],
                bindings: [],
                conflicts: [],
                activity: [],
                outbox: [],
                errors: [],
                sync: { online: true },
                daemon: { running: true },
                devices: [],
                deviceId: "mac",
                background: true,
              };
            }
            if (command === "sync_progress") {
              return { user: "user", progress: null };
            }
            calls.push({ command, args });
            if (command === "auth_capabilities") {
              return { repositories: { github: 0 } };
            }
            if (command === "discover_projects") {
              if (failDiscovery) {
                failDiscovery = false;
                throw new Error("Unable to read recent projects");
              }
              return {
                projects: discovered,
                tools: { claude: true, codex: true, pi: true },
                truncated: Boolean(incomplete),
                incomplete: Boolean(incomplete),
              };
            }
            if (command === "cloud_action" && args.action === "create") {
              const input = args.input as { name: string };
              created = { id: "created-1", name: input.name, paths: [] };
              return { id: "created-1" };
            }
            if (command === "connect_project_sources") {
              const paths = args.paths as string[];
              if (created && args.id === created.id) {
                created.paths = paths;
              } else {
                connectedPaths = paths;
              }
              return true;
            }
            if (command === "plugin:dialog|open") {
              if (failBrowse) {
                failBrowse = false;
                throw new Error("Unable to open folder picker");
              }
              if (duplicateOnly) {
                duplicateOnly = false;
                return [duplicate];
              }
              const fresh = "/Users/dev/Work/brand-new-plain-folder";
              return browseDuplicates ? [duplicate, fresh] : [fresh];
            }
            if (command.startsWith("plugin:")) return null;
            return {};
          },
        },
      });
    },
    options,
  );
  await page.goto("/");
}

test("skipped onboarding user connects yesterday's non-Git workspace from Add Project and searches older ones", async ({
  page,
}) => {
  await setupDiscoveryApp(page, { incomplete: true });
  await page
    .getByRole("region", { name: "Project setup" })
    .getByRole("button", { name: "Add project", exact: true })
    .click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toHaveAccessibleName("Create project");

  // Leads with Recent projects: yesterday's non-Git workspace is visible; older & weak-signal Downloads are hidden behind All discovered.
  await expect(dialog.getByText("Recent projects")).toBeVisible();
  await expect(dialog.getByText("client-notes", { exact: true })).toBeVisible();
  await expect(
    dialog.getByText("legacy-archive", { exact: true }),
  ).toBeHidden();
  await expect(dialog.getByText("tmp-download", { exact: true })).toBeHidden();
  await expect(
    dialog.getByText("Some history couldn’t be scanned."),
  ).toBeVisible();

  // Search finds older projects without needing to click All discovered.
  const search = dialog.getByRole("searchbox", { name: "Search projects" });
  await search.fill("legacy");
  await expect(
    dialog.getByText("legacy-archive", { exact: true }),
  ).toBeVisible();
  await search.fill("");

  // Selecting yesterday's non-Git workspace auto-fills Project name.
  await dialog.getByRole("checkbox", { name: /client-notes/ }).check();
  await expect(
    dialog.getByRole("textbox", { name: "Project name" }),
  ).toHaveValue("client-notes");
  await search.press("Enter");
  await expect(dialog).toBeVisible();
  expect(
    await page.evaluate(() =>
      (window as unknown as { discoveryCalls: Call[] }).discoveryCalls.some(
        ({ command }) => command === "cloud_action",
      ),
    ),
  ).toBe(false);

  expect(
    (await new AxeBuilder({ page }).include('[role="dialog"]').analyze())
      .violations,
  ).toEqual([]);

  await dialog
    .getByRole("button", { name: "Create project", exact: true })
    .click();
  await expect(dialog).toBeHidden();

  const calls = await page.evaluate(
    () => (window as unknown as { discoveryCalls: Call[] }).discoveryCalls,
  );
  expect(
    calls.find((c) => c.command === "connect_project_sources")?.args,
  ).toEqual({
    id: "created-1",
    paths: ["/Users/dev/Work/client-notes"],
  });
});

test("folder with no agent history connects directly via Browse folders from Connect folder", async ({
  page,
}) => {
  await setupDiscoveryApp(page, { hasExistingProject: true });
  await page
    .getByRole("button", { name: "Connect folder", exact: true })
    .click();
  const dialog = page.getByRole("dialog");
  await expect(dialog).toHaveAccessibleName("Connect folder to Orka");
  await expect(dialog.getByText("Suggested match")).toBeVisible();

  await dialog.getByRole("button", { name: "Browse folders" }).click();
  await expect(
    dialog.getByRole("checkbox", { name: /brand-new-plain-folder/ }),
  ).toBeChecked();
  await dialog
    .getByRole("button", { name: "Connect folder", exact: true })
    .click();
  await expect(dialog).toBeHidden();

  const calls = await page.evaluate(
    () => (window as unknown as { discoveryCalls: Call[] }).discoveryCalls,
  );
  expect(
    calls.find((c) => c.command === "connect_project_sources")?.args,
  ).toEqual({
    id: "existing",
    paths: ["/Users/dev/Work/brand-new-plain-folder"],
    sourceId: undefined,
  });
});

test("failed discovery and folder browsing can be retried", async ({
  page,
}) => {
  await setupDiscoveryApp(page, {
    hasExistingProject: true,
    discoveryFails: true,
    browseFails: true,
  });
  await page
    .getByRole("button", { name: "Connect folder", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Connect folder to Orka" });
  await expect(dialog.getByRole("alert")).toContainText(
    "Unable to read recent projects",
  );
  await dialog.getByRole("button", { name: "Rescan" }).click();
  await expect(dialog.getByText("Suggested match")).toBeVisible();
  const browse = dialog.getByRole("button", { name: "Browse folders" });
  await browse.click();
  await expect(dialog.getByRole("alert")).toContainText(
    "Unable to open folder picker",
  );
  await browse.click();
  await expect(
    dialog.getByRole("checkbox", { name: /brand-new-plain-folder/ }),
  ).toBeChecked();
});

for (const state of ["recent", "incomplete", "connected"] as const) {
  test(`${state} projects leave the sharing controls visible in a compact window`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 900, height: 640 });
    await setupDiscoveryApp(page, {
      compactResults: state === "connected" ? "connected" : "recent",
      incomplete: state === "incomplete",
    });
    await page
      .getByRole("region", { name: "Project setup" })
      .getByRole("button", { name: "Add project", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Create project" });
    await expect(
      dialog.getByText("workspace-0", { exact: true }),
    ).toBeVisible();
    if (state === "connected") {
      const connected = dialog.getByRole("checkbox", { name: /workspace-0/ });
      await expect(connected).toBeDisabled();
      await connected.focus();
      await expect(connected).toBeFocused();
      await page.keyboard.press("Space");
      await expect(connected).not.toBeChecked();
      expect(
        (await new AxeBuilder({ page }).include('[role="dialog"]').analyze())
          .violations,
      ).toEqual([]);
    }
    for (const label of ["Memories", "Sessions", "Plans", "Skills"]) {
      await expect(
        dialog.getByRole("combobox", { name: `${label} sharing`, exact: true }),
      ).toBeInViewport({ ratio: 1 });
    }
    await page.screenshot({
      path: info.outputPath(`add-project-${state}-compact.png`),
    });
  });
}

for (const mode of ["create", "connect"]) {
  test(`duplicate folder picks are recoverable when users ${mode} a project`, async ({
    page,
  }) => {
    const creating = mode === "create";
    await setupDiscoveryApp(page, {
      hasExistingProject: !creating,
      browseDuplicates: true,
    });
    const entry = creating
      ? page.getByRole("region", { name: "Project setup" })
      : page;
    await entry
      .getByRole("button", {
        name: creating ? "Add project" : "Connect folder",
        exact: true,
      })
      .click();
    const dialog = page.getByRole("dialog", {
      name: creating ? "Create project" : "Connect folder to Orka",
    });
    const duplicate = dialog.getByRole("checkbox", {
      name: /connected-folder/,
    });
    await expect(duplicate).toBeDisabled();
    const browse = dialog.getByRole("button", { name: "Browse folders" });
    await browse.click();
    await expect(dialog.getByRole("alert")).toContainText(
      "Choose a folder that is not already connected.",
    );
    await expect(duplicate).not.toBeChecked();
    await browse.click();
    await expect(
      dialog.getByRole("checkbox", { name: /brand-new-plain-folder/ }),
    ).toBeChecked();
    await expect(duplicate).not.toBeChecked();
    await dialog
      .getByRole("button", {
        name: creating ? "Create project" : "Connect folder",
        exact: true,
      })
      .click();
    await expect(dialog).toBeHidden();
    const calls = await page.evaluate(
      () => (window as unknown as { discoveryCalls: Call[] }).discoveryCalls,
    );
    expect(
      calls.find(({ command }) => command === "connect_project_sources")?.args,
    ).toMatchObject({
      paths: ["/Users/dev/Work/brand-new-plain-folder"],
    });
  });
}
