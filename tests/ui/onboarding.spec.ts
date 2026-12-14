import { setSharingMode } from "./fixtures/sharing-mode.js";
import { test, expect, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";

test.describe("Retina artwork", () => {
  test.use({ deviceScaleFactor: 2, viewport: { width: 1440, height: 900 } });

  test("keeps Figma geometry while rendering Retina artwork", async ({
    page,
    context,
  }, info) => {
    await fixture(page, { step: "select" });
    const illustration = page.locator(".onboarding-flow__illustration img");
    await expect(illustration).toHaveJSProperty("naturalWidth", 64);
    expect(
      await illustration.evaluate(
        (image: HTMLImageElement) => image.currentSrc,
      ),
    ).toContain("@2x.png");
    expect(await illustration.boundingBox()).toMatchObject({
      width: 64,
      height: 64,
    });
    await illustration.screenshot({
      path: info.outputPath("retina-folder.png"),
    });
    for (const tool of ["Claude Code", "Codex"]) {
      const image = page
        .getByRole("img", { name: tool, exact: true })
        .nth(tool === "Codex" ? 2 : 1);
      await expect(image).toHaveJSProperty("naturalWidth", 28);
      expect(
        await image.evaluate((element: HTMLImageElement) => element.currentSrc),
      ).toContain("@2x.png");
      const bounds = await image.boundingBox();
      expect(bounds).toMatchObject({ width: 28, height: 28 });
      await page.screenshot({
        clip: { x: bounds!.x, y: bounds!.y, width: 28, height: 28 },
        path: info.outputPath(
          tool === "Codex" ? "retina-codex.png" : "retina-claude.png",
        ),
      });
    }
    await page.screenshot({ path: info.outputPath("retina-selection.png") });
    await page.getByRole("button", { name: "Proceed", exact: true }).click();
    await expect(illustration).toHaveJSProperty("naturalWidth", 64);
    expect(
      await illustration.evaluate(
        (image: HTMLImageElement) => image.currentSrc,
      ),
    ).toContain("@2x.png");
    expect(await illustration.boundingBox()).toMatchObject({
      width: 64,
      height: 64,
    });
    await illustration.screenshot({ path: info.outputPath("retina-sync.png") });
    const invite = await context.newPage();
    await fixture(invite, { step: "invite", projectNames: ["Orka", "Nimbus"] });
    const people = invite.locator(".onboarding-flow__illustration img");
    await expect(people).toHaveJSProperty("naturalWidth", 64);
    expect(
      await people.evaluate((image: HTMLImageElement) => image.currentSrc),
    ).toContain("@2x.png");
    expect(await people.boundingBox()).toMatchObject({ width: 64, height: 64 });
    await people.screenshot({ path: info.outputPath("retina-invite.png") });
    await invite.close();
  });
});

const photo =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a3ioAAAAASUVORK5CYII=";
async function fixture(
  page: Page,
  options: {
    step?: string;
    empty?: boolean;
    pauseSync?: boolean;
    failProfile?: boolean;
    legacyProfile?: boolean;
    blocked?: boolean;
    backgroundFailure?: boolean;
    backgroundError?: string;
    background?: boolean;
    connected?: boolean;
    location?: boolean;
    sample?: boolean;
    ambiguous?: boolean;
    suggestedMatch?: boolean;
    localExclusions?: boolean;
    destinationChanged?: boolean;
    legacyMatch?: boolean;
    pauseDiscovery?: boolean;
    reverseRank?: boolean;
    repositories?: Record<string, string>;
    activity?: Record<
      string,
      { lastActiveAt?: number; sessions?: number; sessionsPartial?: boolean }
    >;
    staleRows?: string[];
    unselectedStaleRows?: string[];
    unknownFolderPaths?: string[];
    goneFolderPicks?: string[];
    missingFolderPaths?: string[];
    excludedHistoryPaths?: string[];
    blockedFolderPicks?: string[];
    worktreePaths?: Record<string, string[]>;
    linkedWorktreePaths?: Record<string, string[]>;
    staleSelection?: string[];
    unselected?: number[];
    savedPicks?: string[];
    legacyPicks?: string[];
    pickFolders?: string[];
    historyDenied?: boolean;
    historyIncomplete?: boolean;
    historyTruncated?: boolean;
    pauseFirstRecheck?: boolean;
    restoredUnreadable?: number[];
    clipboardFailure?: boolean;
    projectNames?: string[];
    reviewPending?: boolean;
    folder?: string;
    partialSync?: boolean;
    unconnectedProject?: boolean;
    pauseCheckpoints?: boolean;
    pauseInvites?: boolean;
    emailInvites?: boolean;
    /** The service asks the inviter to choose each teammate's role. */
    knowledgeRoles?: boolean;
    repositoryEnabled?: boolean;
  } = {},
) {
  await page.addInitScript(
    ({ options }) => {
      const checkpointControls = {
        paused: options.pauseCheckpoints ?? false,
        fail: false,
        pending: [] as (() => void)[],
        release() {
          this.paused = false;
          this.pending.splice(0).forEach((resolve) => resolve());
        },
      };
      Object.assign(window, { checkpointControls });
      const inviteControls = {
        paused: options.pauseInvites ?? false,
        pending: [] as (() => void)[],
        release() {
          this.paused = false;
          this.pending.splice(0).forEach((resolve) => resolve());
        },
      };
      Object.assign(window, { inviteControls });
      const names = options.projectNames ?? [
        "Orka",
        "Nimbus",
        "Zephyr",
        "Quasar",
        "Nebula",
        "Pulsar",
        "Aether",
      ];
      const pickRow = (path: string) => ({
        name: path.split("/").pop() ?? path,
        path,
        displayPath: path,
        sources: ["claude"],
        readable: true,
        lastActiveAt: 1,
      });
      let rechecks = 0;
      const projects = (options.sample ? names.slice(0, 3) : names).map(
        (name, index) => ({
          name,
          // The first name was used an hour ago, each next one a day earlier.
          ...(options.activity?.[name] ?? {
            lastActiveAt: Date.now() - (1 + 24 * index) * 3_600_000,
            sessions: Math.max(1, 48 - 5 * index),
            sessionsPartial: false,
          }),
          repository: options.repositories?.[name],
          relevance: options.reverseRank ? index : names.length - index,
          worktreePaths: options.worktreePaths?.[name],
          linkedWorktreePaths: options.linkedWorktreePaths?.[name],
          path: `/Users/fixture/Developer/${name.toLowerCase()}`,
          displayPath: `~/Developer/${name.toLowerCase()}`,
          sources:
            index === 1
              ? ["claude"]
              : index > 2 && index < 6
                ? ["codex"]
                : ["claude", "codex"],
          readable: !(options.blocked && index === 2),
          ...(options.step === "invite"
            ? { projectId: `p-${index}`, status: "synced" }
            : {}),
          ...(options.partialSync && index < 2
            ? {
                projectId: `p-${index}`,
                status: index === 0 ? "synced" : "syncing",
              }
            : {}),
          ...(options.localExclusions && index > 0
            ? {
                issues:
                  index === 1
                    ? [
                        {
                          error: "Package contains symlink",
                          item: "design-review",
                        },
                      ]
                    : [
                        {
                          error: "Session exceeds 128 MB; source preserved",
                          item: "session.jsonl",
                        },
                      ],
              }
            : {}),
          ...(options.step === "offline" || options.step === "sync-error"
            ? {
                projectId: options.destinationChanged
                  ? undefined
                  : `p-${index}`,
                status: options.destinationChanged
                  ? "error"
                  : options.step === "offline"
                    ? index === 0
                      ? "synced"
                      : "error"
                    : index < (options.localExclusions ? 1 : 2)
                      ? "synced"
                      : "error",
                error: options.destinationChanged
                  ? "This folder’s connection changed. Review the destination before syncing."
                  : options.localExclusions && index > 0
                    ? index === 1
                      ? "Package contains symlink"
                      : "Session exceeds 128 MB; source preserved"
                    : options.step === "sync-error" && index === 2
                      ? "Connected folder unavailable"
                      : undefined,
              }
            : {}),
        }),
      );
      let draft = JSON.parse(
        sessionStorage.getItem("onboarding-draft") ?? "null",
      ) ?? {
        step: options.step ?? "profile",
        projects:
          options.step && options.step !== "empty"
            ? [
                ...projects.map((project, index) => ({
                  ...project,
                  readable:
                    project.readable &&
                    !(options.restoredUnreadable ?? []).includes(index),
                  ...((options.savedPicks ?? []).includes(project.path)
                    ? { folderPick: true }
                    : {}),
                })),
                ...(options.savedPicks ?? [])
                  .filter(
                    (path) =>
                      !projects.some((project) => project.path === path),
                  )
                  .map((path) => ({ ...pickRow(path), folderPick: true })),
                ...(options.blockedFolderPicks ?? []).map((path) => ({
                  ...pickRow(path),
                  folderPick: true,
                })),
                ...(options.legacyPicks ?? []).map((path) => ({
                  ...pickRow(path),
                  sources: [],
                  lastActiveAt: 0,
                  sessions: 0,
                })),
                ...(options.staleRows ?? []).map((path) => ({
                  name: path.split("/").pop() ?? path,
                  path,
                  displayPath: path,
                  sources: ["claude"],
                  readable: true,
                  lastActiveAt: 1,
                })),
                ...(options.goneFolderPicks ?? []).map((path) => ({
                  name: path.split("/").pop() ?? path,
                  path,
                  displayPath: path,
                  sources: ["claude"],
                  readable: true,
                  lastActiveAt: 1,
                  folderPick: true,
                })),
              ]
            : [],
        selected:
          options.step && !["discover", "empty"].includes(options.step)
            ? [
                ...projects
                  .map((p) => p.path)
                  .filter(
                    (_, index) => !(options.unselected ?? []).includes(index),
                  ),
                ...(options.savedPicks ?? []).filter(
                  (path) => !projects.some((project) => project.path === path),
                ),
                ...(options.blockedFolderPicks ?? []),
                ...(options.legacyPicks ?? []),
                ...(options.staleRows ?? []).filter(
                  (path) => !options.unselectedStaleRows?.includes(path),
                ),
                ...(options.goneFolderPicks ?? []),
                ...(options.staleSelection ?? []),
              ]
            : [],
        folder: options.folder ?? "",
        sharing: {
          memory: true,
          session: true,
          plan: true,
          skill: true,
        },
      };
      let profile = JSON.parse(
        sessionStorage.getItem("onboarding-profile") ?? "null",
      ) ?? {
        displayName: "Alex",
        jobRole: null,
        avatarUrl: null,
        avatarData: null,
        detailsSupported: !options.legacyProfile,
        supported: !options.legacyProfile,
      };
      let active = true;
      let background = options.background ?? false;
      let catalog: any[] =
        options.step === "invite"
          ? projects.map((project, index) => ({
              id: `p-${index}`,
              name: project.name,
              role: "owner",
              sources: [
                {
                  id: `source-${index}`,
                  name: project.name,
                  path: project.path,
                },
              ],
            }))
          : [];
      let invite = 0;
      const calls: { command: string; args: any }[] = [];
      const clipboard: string[] = [];
      let clipboardFailure = options.clipboardFailure;
      const pickers: any[] = [];
      Object.defineProperty(navigator, "clipboard", {
        value: {
          writeText: async (value: string) => {
            if (clipboardFailure) {
              clipboardFailure = false;
              throw new Error("Couldn’t copy the invite. Try again.");
            }
            clipboard.push(value);
          },
        },
        configurable: true,
      });
      Object.assign(window, {
        onboardingCalls: calls,
        onboardingClipboard: clipboard,
        onboardingPickers: pickers,
        isTauri: true,
        __TAURI_INTERNALS__: {
          transformCallback: () => 1,
          unregisterCallback: () => {},
          invoke: async (command: string, args: any = {}) => {
            if (command === "snapshot")
              return {
                user: "user",
                profile: "default",
                config: {
                  apiUrl: "https://cloud.example.test",
                  mode: "cloud",
                  cloudUrl: "https://cloud.example.test",
                  selfHostedUrl: "",
                  syncMinutes: 15,
                },
                projects: options.unconnectedProject
                  ? [
                      {
                        id: "unconnected",
                        name: "Unconnected project",
                        role: "owner",
                        sources: [],
                      },
                      ...catalog,
                    ]
                  : catalog,
                resources: [],
                drafts: options.reviewPending
                  ? catalog.map((project) => ({
                      id: `draft-${project.id}`,
                      projectId: project.id,
                      status: "local",
                      createdAt: "2026-11-13T10:00:00Z",
                      resource: {
                        resourceId: `memory-${project.id}`,
                        projectId: project.id,
                        kind: "memory",
                        source: "shared",
                        logicalPath: "instructions/AGENTS.md",
                        title: "Project instructions",
                        files: [],
                        revision: 0,
                        owner: "user",
                        updatedBy: "user",
                        updatedAt: "2026-11-13T10:00:00Z",
                        deleted: false,
                      },
                    }))
                  : [],
                bindings: [],
                conflicts: [],
                activity: [],
                outbox: [],
                errors: [],
                sync: null,
                daemon: null,
                devices: [],
                deviceId: "device",
                background,
                onboarding: {
                  active,
                  draft,
                  setup:
                    !active && (draft.deferred || draft.step === "syncing")
                      ? draft
                      : null,
                  location: {
                    ok: options.location !== false,
                    path: "/Applications/Orka.app",
                  },
                },
                accountProfile: profile,
              };
            if (command === "plugin:dialog|open") {
              pickers.push(args.options);
              const chosen =
                args.options?.defaultPath ??
                options.pickFolders?.[pickers.length - 1] ??
                "/Users/fixture/Developer/orka";
              return args.options?.multiple ? [chosen] : chosen;
            }
            if (command.startsWith("plugin:")) return null;
            calls.push({ command, args });
            if (command === "governance_command" && args.action === "catalog")
              return {
                governed: true,
                owner: true,
                policyRevision: 1,
                policy: {},
                access: {},
                members: [],
                memberRules: [],
                resourceCount: 0,
                requests: [],
              };
            if (
              command === "repository_command" &&
              args.action === "capabilities"
            )
              return { enabled: options.repositoryEnabled ?? false };
            if (command === "auth_capabilities")
              return {
                version: 1,
                auth: { github: true, magicLink: true, password: false },
              };
            if (command === "background_agent") {
              if (options.backgroundError && args.enabled)
                throw new Error(options.backgroundError);
              if (options.backgroundFailure && args.enabled)
                throw new Error(
                  "Enable Orka in macOS Login Items to start the sync service",
                );
              background = args.enabled;
              return {};
            }
            if (
              command === "cloud_action" &&
              args.action === "invite-capabilities"
            )
              return {
                email: options.emailInvites ?? false,
                ...(options.knowledgeRoles && { knowledgeRoles: true }),
              };
            if (command === "cloud_action" && args.action === "invite") {
              if (inviteControls.paused)
                await new Promise<void>((resolve) =>
                  inviteControls.pending.push(resolve),
                );
              if (args.input.email)
                return { sent: true, email: args.input.email };
              return {
                token: `token-${++invite}`,
                url: `https://cloud.example.test/join/token-${invite}`,
              };
            }
            if (command === "onboarding_command") {
              const { action, input } = args;
              if (action === "profile") return profile;
              if (action === "save-profile") {
                if (options.failProfile)
                  throw new Error("Couldn’t save your profile. Try again.");
                profile = { ...profile, ...input };
                sessionStorage.setItem(
                  "onboarding-profile",
                  JSON.stringify(profile),
                );
                return profile;
              }
              if (action === "checkpoint") {
                if (checkpointControls.paused)
                  await new Promise<void>((resolve) =>
                    checkpointControls.pending.push(resolve),
                  );
                if (checkpointControls.fail)
                  throw new Error("Couldn’t save your choices. Try again.");
                draft = input;
                sessionStorage.setItem(
                  "onboarding-draft",
                  JSON.stringify(draft),
                );
                return { ok: true };
              }
              if (action === "check-discovered-folders") {
                if (options.pauseFirstRecheck && !rechecks++)
                  await new Promise((resolve) =>
                    Object.assign(window, { resolveRecheck: resolve }),
                  );
                const missing = new Set([
                  ...(options.goneFolderPicks ?? []),
                  ...(options.missingFolderPaths ?? []),
                  ...(options.excludedHistoryPaths ?? []).filter((path) =>
                    input.historyPaths?.includes(path),
                  ),
                ]);
                return Object.fromEntries(
                  input.paths.map((path: string) => [
                    path,
                    missing.has(path)
                      ? null
                      : sessionStorage.getItem("restored-folder-access") ===
                          path ||
                        (!options.unknownFolderPaths?.includes(path) &&
                          !options.blockedFolderPicks?.includes(path)),
                  ]),
                );
              }
              if (action === "discover") {
                if (input.path) {
                  const project = projects.find((p) => p.path === input.path);
                  return {
                    projects: [
                      { ...(project ?? pickRow(input.path)), readable: true },
                    ],
                  };
                }
                if (options.historyDenied)
                  throw new Error(
                    "Orka couldn’t read your coding history. Check Privacy & Security in System Settings, or choose a folder instead.",
                  );
                const history = {
                  projects: options.empty
                    ? []
                    : projects.filter(
                        (project) =>
                          project.path !==
                          sessionStorage.getItem("omit-project-from-history"),
                      ),
                  incomplete: options.historyIncomplete,
                  truncated: options.historyTruncated,
                };
                return options.pauseDiscovery
                  ? new Promise((resolve) => {
                      Object.assign(window, {
                        resolveDiscovery: () => resolve(history),
                      });
                    })
                  : history;
              }
              if (action === "review")
                return {
                  ...(options.suggestedMatch || options.destinationChanged
                    ? {
                        catalog: [
                          {
                            id: "existing-1",
                            name: options.destinationChanged
                              ? "Team Orka"
                              : "Personal Orka",
                            role: "owner",
                          },
                        ],
                      }
                    : {}),
                  matches: options.legacyMatch
                    ? {
                        [projects[0].path]: {
                          requiresChoice: true,
                          projects: [
                            {
                              id: "legacy",
                              name: "Existing Orka",
                              role: "owner",
                              sourceId: null,
                              sources: [
                                { id: "frontend", name: "Frontend" },
                                { id: "backend", name: "Backend" },
                              ],
                            },
                          ],
                        },
                      }
                    : options.destinationChanged
                      ? {
                          [projects[0].path]: {
                            connectedId: "existing-1",
                            connectedName: "Team Orka",
                          },
                        }
                      : options.suggestedMatch
                        ? {
                            [projects[0].path]: {
                              suggestedId: "existing-1",
                            },
                          }
                        : options.ambiguous
                          ? {
                              [projects[0].path]: {
                                projects: [
                                  {
                                    id: "existing-1",
                                    name: "Personal Orka",
                                    role: "owner",
                                  },
                                  {
                                    id: "existing-2",
                                    name: "Team Orka",
                                    role: "member",
                                  },
                                ],
                              },
                            }
                          : {},
                  supported: true,
                };
              if (action === "batch-sync") {
                if (args.onConnectionConfirmed) {
                  Object.assign(window, {
                    confirmOnboardingConnection: () =>
                      args.onConnectionConfirmed.onmessage(true),
                  });
                }
                if (options.pauseSync) return new Promise(() => {});
                draft = {
                  ...draft,
                  step: "ready",
                  projects: draft.projects.map((p: any, index: number) => ({
                    ...p,
                    projectId: `p-${index}`,
                    status: "synced",
                    reviewPending: options.reviewPending ? 1 : 0,
                  })),
                };
                catalog = draft.projects.map((p: any) => ({
                  id: p.projectId,
                  name: p.name,
                  role: "owner",
                  sources: [
                    { id: p.projectId + "-source", name: p.name, path: p.path },
                  ],
                }));
                return draft;
              }
              if (action === "progress") return draft;
              if (action === "setup-status")
                return {
                  hooks: {
                    claude: {
                      installed: true,
                      ...(options.connected
                        ? { seenAt: "2026-10-23T00:00:00Z" }
                        : {}),
                    },
                    codex: {
                      installed: true,
                      ...(options.connected
                        ? { seenAt: "2026-10-23T00:00:00Z" }
                        : {}),
                    },
                  },
                  background: { enabled: background, running: background },
                };
              if (action === "app-location") return { ok: false };
              if (action === "folder-access") return { ok: true };
              if (action === "resume-setup") {
                draft.deferred = false;
                active = true;
                return { ok: true };
              }
              if (action === "complete") {
                draft.deferred = input.defer;
                active = false;
                return { ok: true };
              }
            }
            return {};
          },
        },
      });
    },
    { options },
  );
  await page.goto("/");
}
const calls = (page: Page) =>
  page.evaluate(
    () => (window as any).onboardingCalls as { command: string; args: any }[],
  );

async function watchButtonDisabling(page: Page) {
  await page.locator("body").waitFor();
  await page.evaluate(() => {
    const disabledButtons: string[] = [];
    new MutationObserver((records) => {
      for (const record of records) {
        const button = record.target as HTMLButtonElement;
        if (button.matches("button") && button.disabled)
          disabledButtons.push(button.textContent ?? "");
      }
    }).observe(document.querySelector(".onboarding-flow")!, {
      subtree: true,
      attributes: true,
      attributeFilter: ["disabled"],
    });
    Object.assign(window, { disabledButtons });
  });
}

test("project toggles stay responsive without flashing disabled buttons while choices save", async ({
  page,
}) => {
  await fixture(page, { step: "select", pauseCheckpoints: true });
  await watchButtonDisabling(page);
  await page.getByRole("checkbox").nth(0).uncheck();
  await page.getByRole("checkbox").nth(1).uncheck();
  await expect(
    page.getByText("5 of 7 selected", { exact: true }),
  ).toBeVisible();
  expect(await page.evaluate(() => (window as any).disabledButtons)).toEqual(
    [],
  );
  await expect(
    page.getByRole("button", { name: "Proceed", exact: true }),
  ).toBeEnabled();
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  expect(
    (await calls(page)).some((call) => call.args.action === "review"),
  ).toBe(false);
  await page.evaluate(() => (window as any).checkpointControls.release());
  await expect(
    page.getByRole("heading", { name: "Sync Project", exact: true }),
  ).toBeVisible();
  const reviewed = (await calls(page)).find(
    (call) => call.args.action === "review",
  );
  expect(reviewed?.args.input.paths).toHaveLength(5);
  expect(reviewed?.args.input.paths).not.toContain(
    "/Users/fixture/Developer/orka",
  );
  expect(reviewed?.args.input.paths).not.toContain(
    "/Users/fixture/Developer/nimbus",
  );
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await page.reload();
  await expect(
    page.getByText("5 of 7 selected", { exact: true }),
  ).toBeVisible();
});

test("sharing toggles do not flash buttons and unsaved choices cannot start sync", async ({
  page,
}) => {
  await fixture(page, { step: "review", pauseCheckpoints: true });
  await watchButtonDisabling(page);
  await setSharingMode(
    page.getByRole("combobox", { name: "Sessions sharing", exact: true }),
    false,
  );
  await setSharingMode(
    page.getByRole("combobox", { name: "Memories sharing", exact: true }),
    false,
  );
  await setSharingMode(
    page.getByRole("combobox", { name: "Sessions sharing", exact: true }),
    true,
  );
  await expect(
    page.getByRole("combobox", { name: "Memories sharing", exact: true }),
  ).toContainText("Only when asked");
  expect(await page.evaluate(() => (window as any).disabledButtons)).toEqual(
    [],
  );
  await page
    .getByRole("button", { name: "Start Syncing", exact: true })
    .click();
  expect(
    (await calls(page)).some((call) => call.args.action === "batch-sync"),
  ).toBe(false);
  await page.evaluate(() => {
    (window as any).checkpointControls.fail = true;
    (window as any).checkpointControls.release();
  });
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t save your choices",
  );
  await expect(
    page.getByRole("button", { name: "Start Syncing", exact: true }),
  ).toBeEnabled();
  expect(
    (await calls(page)).some((call) => call.args.action === "batch-sync"),
  ).toBe(false);
  await page.evaluate(() => {
    (window as any).checkpointControls.fail = false;
  });
  await page
    .getByRole("button", { name: "Start Syncing", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Sync Complete", exact: true }),
  ).toBeVisible();
  const saved = (await calls(page))
    .filter((call) => call.args.action === "checkpoint")
    .at(-1);
  expect(saved?.args.input.sharing).toMatchObject({
    memory: false,
    session: true,
    plan: true,
    skill: true,
  });
});

test("pending memories keep owner review available after setup without claiming publication", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    reviewPending: true,
  });
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await page
    .getByRole("button", { name: "Start Syncing", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Projects connected", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("heading", { name: "Sync Complete", exact: true }),
  ).toHaveCount(0);
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("pending-review-completion.png"),
  });
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await page.getByRole("button", { name: "Not now", exact: true }).click();
  await page.getByRole("button", { name: "Open Orka", exact: true }).click();
  const chip = page.locator(".workspace-header .sync-status");
  await expect(chip).toHaveAttribute(
    "aria-label",
    "Sync off, 1 item needs you",
  );
  await chip.click();
  const row = page
    .getByRole("dialog", { name: "Sync status and notifications" })
    .locator(".sync-needs-row");
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("Local changes ready to share");
  await row.getByRole("button", { name: /^Review / }).click();
  const local = page
    .getByRole("region", { name: "Reviews", exact: true })
    .getByRole("region", { name: /^On this Mac \d+$/ });
  await expect(
    local.getByRole("button", { name: "Project instructions", exact: true }),
  ).toBeVisible();
  await expect(
    local.getByRole("row", { name: /Project instructions/ }),
  ).toContainText("Local edits");
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("pending-review-after-setup.png"),
  });
  expect(
    (await calls(page)).some(
      (call) =>
        call.command === "governance_command" &&
        ["publish", "submit-draft"].includes(call.args.action),
    ),
  ).toBe(false);
});

test("profile matches Figma and saves a job role and a bounded uploaded photo", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page);
  await expect(
    page.getByRole("button", { name: "Setup Profile", exact: true }),
  ).toBeDisabled();
  await expect(
    page.getByRole("combobox", { name: "Role", exact: true }),
  ).toHaveAttribute("aria-required", "true");
  await page.getByLabel("Your Name").press("Enter");
  await page.locator("form.onboarding-profile").dispatchEvent("submit");
  expect(
    (await calls(page)).filter((c) => c.args.action === "save-profile"),
  ).toHaveLength(0);
  await expect(
    page.getByRole("heading", { name: "Set up your profile" }),
  ).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  const card = await page.locator(".onboarding-entry__card").boundingBox();
  expect(card).toMatchObject({ x: 480, y: 105, width: 480 });
  expect(card?.height).toBeCloseTo(514, 1);
  const avatar = await page
    .getByRole("button", { name: "Change profile photo" })
    .boundingBox();
  expect(avatar?.width).toBe(72);
  expect(avatar?.height).toBe(72);
  expect(
    (
      await page
        .getByRole("img", { name: "Profile photo", exact: true })
        .boundingBox()
    )?.width,
  ).toBe(72);
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("profile-1440.png"),
  });
  const audit = (await new AxeBuilder({ page }).analyze()).violations;
  expect(audit.map((violation) => violation.id)).toEqual(["color-contrast"]);
  expect(audit[0].nodes).toHaveLength(1);
  expect(audit[0].nodes[0].html).toContain("Select your role");
  await page.getByRole("combobox", { name: "Role", exact: true }).click();
  await page.getByRole("option", { name: "Designer", exact: true }).click();
  await page.getByLabel("Upload profile photo").setInputFiles({
    name: "avatar.png",
    mimeType: "image/png",
    buffer: Buffer.from(photo, "base64"),
  });
  await expect(
    page.getByRole("button", { name: "Setup Profile", exact: true }),
  ).toBeEnabled();
  const submit = page.getByRole("button", {
    name: "Setup Profile",
    exact: true,
  });
  await page.getByLabel("Your Name").fill("   ");
  await expect(submit).toBeDisabled();
  await expect(submit).toHaveCSS("background-image", "none");
  await page.getByLabel("Your Name").fill("Alex");
  await expect(submit).toBeEnabled();
  await expect(submit).toHaveCSS("background-image", /email-button-texture/);
  await page.screenshot({ path: info.outputPath("profile-active.png") });
  await page.setViewportSize({ width: 900, height: 640 });
  await expect(submit).toBeInViewport();
  await page.screenshot({ path: info.outputPath("profile-active-900.png") });
  await page
    .getByRole("button", { name: "Setup Profile", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Add Project", exact: true }),
  ).toBeVisible();
  const input = (await calls(page)).find(
    (c) =>
      c.command === "onboarding_command" && c.args.action === "save-profile",
  )?.args.input;
  expect(input).toMatchObject({
    displayName: "Alex",
    jobRole: "design",
    avatarUrl: null,
  });
  expect(input.role).toBeUndefined();
  expect(input.avatarData).toMatch(/^data:image\/png;base64,/);
  expect(input.avatarData.length).toBeLessThan(700000);
});

test("sync can continue inside Orka after dismissing the progress overlay", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page, { step: "select", pauseSync: true });
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await page
    .getByRole("button", { name: "Start Syncing", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toContainText("Syncing your projects");
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("sync-progress.png"),
  });
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("heading", { name: "Syncing your projects", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("0 of 7 projects synced", { exact: true }),
  ).toBeVisible();
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("continue-sync.png"),
  });
  await page
    .getByRole("button", { name: "View sync progress", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Open Orka", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Syncing your projects", exact: true }),
  ).toHaveCount(0);
  expect(
    (await calls(page)).filter((c) => c.args.action === "batch-sync"),
  ).toHaveLength(1);
  expect(
    (await calls(page)).filter((c) => c.args.action === "complete"),
  ).toHaveLength(1);
});

test("onboarding records one confirmed folder attachment after leaving progress", async ({
  page,
}) => {
  await fixture(page, { step: "select", pauseSync: true });
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await page
    .getByRole("button", { name: "Start Syncing", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toContainText("Syncing your projects");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Open Orka", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Syncing your projects", exact: true }),
  ).toHaveCount(0);
  const features = async () =>
    (await calls(page))
      .filter(({ command }) => command === "record_desktop_usage")
      .flatMap(({ args }) =>
        (args.events as string[]).filter(
          (event) =>
            event === "source_connected" || event.startsWith("feature:"),
        ),
      );
  expect(await features()).toEqual([]);
  await page.evaluate(() => {
    const confirm = (
      window as unknown as { confirmOnboardingConnection: () => void }
    ).confirmOnboardingConnection;
    confirm();
    confirm();
  });
  await expect.poll(features).toEqual(["source_connected"]);
});

test("a failed profile save preserves edits and does not advance", async ({
  page,
}) => {
  await fixture(page, { failProfile: true });
  await page.getByLabel("Your Name").fill("Pratham");
  await page.getByRole("combobox", { name: "Role", exact: true }).click();
  await page.getByRole("option", { name: "Designer", exact: true }).click();
  await page
    .getByRole("button", { name: "Setup Profile", exact: true })
    .click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t save");
  await expect(page.getByLabel("Your Name")).toHaveValue("Pratham");
  await expect(
    page.getByRole("heading", { name: "Set up your profile" }),
  ).toBeVisible();
});

for (const size of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`discovery groups source methods before the quiet exit at ${size.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await fixture(page, { step: "discover", repositoryEnabled: true });
    const steps = page.getByRole("list", { name: "Onboarding steps" });
    expect((await steps.boundingBox())!.y).toBeGreaterThanOrEqual(64);
    const draggableBackgrounds = await page.evaluate(() =>
      [
        [120, 48],
        [600, 12],
      ].map(([x, y]) =>
        document.elementFromPoint(x, y)?.getAttribute("data-tauri-drag-region"),
      ),
    );
    expect(draggableBackgrounds).toEqual(["true", "true"]);
    const choices = page.locator(".onboarding-flow__discovery-actions");
    await expect(choices.getByRole("button")).toHaveText([
      "Find my projects",
      "Choose a folder instead",
      "Connect a GitHub repository",
      "Set up later",
    ]);
    const sources = choices.getByRole("group", {
      name: "Choose a project source",
    });
    await expect(sources.getByRole("button")).toHaveCount(2);
    await expect(choices.locator(".ui-button--primary")).toHaveText(
      "Find my projects",
    );
    const defer = choices.getByRole("button", {
      name: "Set up later",
      exact: true,
    });
    await expect(defer).toHaveClass(/ui-button--tertiary/);
    await expect(defer).toBeInViewport();
    await choices
      .getByRole("button", { name: "Find my projects", exact: true })
      .focus();
    await page.keyboard.press("Tab");
    await expect(
      sources.getByRole("button", { name: "Choose a folder instead" }),
    ).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(
      sources.getByRole("button", { name: "Connect a GitHub repository" }),
    ).toBeFocused();
    await page.keyboard.press("Tab");
    await expect(defer).toBeFocused();
  });
}

for (const width of [1440, 900])
  test(`discovery selection stays accurate and uses native commands at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 900 });
    await fixture(page, { step: "discover" });
    await page.evaluate(() => document.fonts.ready);
    await expect(
      page.getByRole("heading", { name: "Add Project" }),
    ).toBeVisible();
    if (width === 1440) {
      expect(
        await page.locator(".onboarding-flow__canvas").boundingBox(),
      ).toMatchObject({ x: 297, y: 0, width: 1143, height: 900 });
    }
    await page.screenshot({
      animations: "disabled",
      path: info.outputPath("discovery.png"),
    });
    await page
      .getByRole("button", { name: "Find my projects", exact: true })
      .click();
    await expect(
      page.getByText("0 of 7 selected", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Proceed", exact: true }),
    ).toBeDisabled();
    await page.getByRole("button", { name: "Select all", exact: true }).click();
    await expect(
      page.getByText("7 of 7 selected", { exact: true }),
    ).toBeVisible();
    const firstRow = await page
      .locator(".onboarding-flow__project")
      .first()
      .boundingBox();
    expect(firstRow?.height).toBe(65);
    const list = page.locator(".onboarding-flow__project-list");
    expect((await list.boundingBox())?.height).toBe(width === 900 ? 260 : 351);
    expect(
      await list.evaluate((element) => element.scrollHeight),
    ).toBeGreaterThan(await list.evaluate((element) => element.clientHeight));
    await page.getByRole("checkbox").last().scrollIntoViewIfNeeded();
    await expect(page.getByRole("checkbox").last()).toBeInViewport();
    await list.evaluate((element) => {
      element.scrollTop = 0;
    });
    await expect(
      page.locator(".onboarding-flow__tools img").first(),
    ).toHaveJSProperty("naturalWidth", 28);
    expect(
      (await page.locator(".onboarding-flow__tool").first().boundingBox())
        ?.width,
    ).toBe(24);
    expect(
      (await page.locator(".onboarding-flow__tools img").first().boundingBox())
        ?.width,
    ).toBe(28);
    await page.screenshot({
      animations: "disabled",
      path: info.outputPath("selection.png"),
    });
    await page
      .getByRole("button", { name: "Unselect all", exact: true })
      .click();
    await expect(
      page.getByText("0 of 7 selected", { exact: true }),
    ).toBeVisible();
    await expect(
      page.getByRole("button", { name: "Proceed", exact: true }),
    ).toBeDisabled();
    await expect(page.locator(".onboarding-flow__project").first()).toHaveCSS(
      "background-color",
      "rgb(18, 18, 18)",
    );
    const checkbox = page.getByRole("checkbox").first();
    await checkbox.check();
    const checkmarkContrast = await checkbox.evaluate((element) => {
      const luminance = (color: string) => {
        const [red, green, blue] = color.match(/\d+/g)!.map((value) => {
          const channel = Number(value) / 255;
          return channel <= 0.04045
            ? channel / 12.92
            : ((channel + 0.055) / 1.055) ** 2.4;
        });
        return red * 0.2126 + green * 0.7152 + blue * 0.0722;
      };
      const fill = luminance(getComputedStyle(element).backgroundColor);
      const checkmark = luminance(
        getComputedStyle(element, "::after").backgroundColor,
      );
      return (
        (Math.max(fill, checkmark) + 0.05) / (Math.min(fill, checkmark) + 0.05)
      );
    });
    expect(checkmarkContrast).toBeGreaterThanOrEqual(3);
    await expect(page.locator(".onboarding-flow__project").first()).toHaveCSS(
      "background-color",
      "rgb(24, 24, 24)",
    );
    await expect(
      page.getByText("1 of 7 selected", { exact: true }),
    ).toBeVisible();
    expect(
      (await calls(page)).some(
        (c) => c.command === "cloud_action" || c.args.action === "batch-sync",
      ),
    ).toBe(false);
    await page.getByRole("button", { name: "Proceed", exact: true }).click();
    await expect(
      page.getByRole("heading", { name: "Sync Project", exact: true }),
    ).toBeVisible();
    expect(await page.getByRole("combobox", { name: /sharing$/ }).count()).toBe(
      4,
    );
    await expect(
      page.getByRole("button", { name: "Start Syncing", exact: true }),
    ).toBeEnabled();
    expect(
      (
        await page
          .locator(".onboarding-flow__sharing-row")
          .first()
          .boundingBox()
      )?.height,
    ).toBe(65);
    await page.screenshot({
      animations: "disabled",
      path: info.outputPath("sharing.png"),
    });
    await setSharingMode(
      page.getByRole("combobox", { name: "Sessions sharing", exact: true }),
      false,
    );
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await expect(
      page.getByText("1 of 7 selected", { exact: true }),
    ).toBeVisible();
    await page.reload();
    await expect(
      page.getByText("1 of 7 selected", { exact: true }),
    ).toBeVisible();
    for (const projectNames of [["Orka"], ["Orka", "Nimbus"]]) {
      const shortList = await page.context().newPage();
      await shortList.setViewportSize({
        width,
        height: width === 900 ? 640 : 900,
      });
      await fixture(shortList, { step: "select", projectNames });
      await shortList
        .getByRole("button", { name: "Unselect all", exact: true })
        .click();
      const shortListContainer = shortList.locator(
        ".onboarding-flow__project-list",
      );
      expect((await shortListContainer.boundingBox())?.height).toBe(
        66 * projectNames.length + 1,
      );
      expect(
        await shortListContainer.evaluate((element) => element.scrollHeight),
      ).toBe(
        await shortListContainer.evaluate((element) => element.clientHeight),
      );
      await expect(
        shortList.getByRole("button", { name: "Proceed", exact: true }),
      ).toBeDisabled();
      await shortList.screenshot({
        path: info.outputPath(
          `selection-${projectNames.length}-unselected.png`,
        ),
        animations: "disabled",
      });
      await shortList.getByRole("checkbox").first().check();
      await expect(
        shortList.getByRole("button", { name: "Proceed", exact: true }),
      ).toBeEnabled();
      await shortList.screenshot({
        path: info.outputPath(`selection-${projectNames.length}-mixed.png`),
        animations: "disabled",
      });
      await shortList.close();
    }
  });

test("profile, projects, sync, background choice, and fresh one-use invites reach the workspace", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page, { step: "select", unconnectedProject: true });
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await setSharingMode(
    page.getByRole("combobox", { name: "Sessions sharing", exact: true }),
    false,
  );
  await page
    .getByRole("button", { name: "Start Syncing", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Sync Complete", exact: true }),
  ).toBeVisible();
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("sync-complete.png"),
  });
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Continue", exact: true }).click();
  await expect(page.getByRole("dialog")).toContainText("Keep projects synced");
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("background.png"),
  });
  await page.getByRole("button", { name: "Not now", exact: true }).click();
  expect(
    (await calls(page)).find((c) => c.command === "background_agent")?.args,
  ).toEqual({ enabled: false });
  const consent = (await calls(page))
    .filter((c) => c.args.action === "checkpoint")
    .find((c) => c.args.input.step === "syncing")?.args.input;
  expect(consent.reviewed).toBe(true);
  expect(consent.sharing).toMatchObject({ session: false });
  await expect(
    page.getByRole("heading", { name: "Invite teammates", exact: true }),
  ).toBeVisible();
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("invites.png"),
  });
  await page
    .getByRole("button", { name: "Invite teammate", exact: true })
    .first()
    .click();
  await page
    .getByRole("button", { name: "Copy invite link", exact: true })
    .click();
  await expect(page.getByRole("status")).toContainText("Link copied.");
  await page.getByRole("button", { name: "Done", exact: true }).click();
  await expect
    .poll(() => page.evaluate(() => (window as any).onboardingClipboard.length))
    .toBe(1);
  await page.getByRole("button", { name: "Open Orka", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Settings", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("combobox", { name: "Select project", exact: true }),
  ).toContainText("Orka");
  await expect(
    page.getByRole("heading", { name: "Connect this Mac", exact: true }),
  ).toHaveCount(0);
  expect(
    (await calls(page)).filter((c) => c.args.action === "complete"),
  ).toHaveLength(1);
});

test("no detected projects can recover through the native folder picker", async ({
  page,
}) => {
  await fixture(page, { step: "discover", empty: true });
  await page
    .getByRole("button", { name: "Find my projects", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "No projects found", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Choose a folder", exact: true })
    .click();
  await expect(
    page.getByText("1 of 1 selected", { exact: true }),
  ).toBeVisible();
  expect(
    (await calls(page)).find(
      (c) => c.args.action === "discover" && c.args.input.path,
    )?.args.input.path,
  ).toBe("/Users/fixture/Developer/orka");
});

for (const width of [1440, 900]) {
  for (const [step, title] of [
    ["folder", "Connect a folder"],
    ["empty", "No projects found"],
    ["access-error", "Folder access needed"],
    ["partial-access", "Some folders need access"],
    ["background-off", "Background sync is off"],
    ["offline", "You’re offline"],
    ["sync-error", "One project needs access"],
  ]) {
    test(`${step} recovery fits ${width}px and retains its Figma layout`, async ({
      page,
    }, info) => {
      await page.setViewportSize({ width, height: width === 900 ? 640 : 900 });
      await fixture(page, {
        step,
        sample: true,
        blocked: step === "partial-access",
        empty: step === "empty",
        folder:
          step === "folder" || step === "access-error"
            ? "~/Documents/zephyr"
            : undefined,
      });
      await expect(
        page.getByRole("heading", { name: title, exact: true }),
      ).toBeVisible();
      await page.evaluate(() => document.fonts.ready);
      const bounds = await page
        .locator(".onboarding-flow__recovery")
        .boundingBox();
      expect(bounds?.width).toBeLessThanOrEqual(520);
      if (width === 1440)
        expect(bounds).toMatchObject({ x: 608.5, y: 100, width: 520 });
      const buttons = page.locator(".onboarding-flow__recovery button");
      for (const button of await buttons.all()) {
        const box = await button.boundingBox();
        expect(box!.x + box!.width).toBeLessThanOrEqual(width);
        expect(box!.y + box!.height).toBeLessThanOrEqual(
          width === 900 ? 640 : 900,
        );
      }
      await page.screenshot({
        animations: "disabled",
        path: info.outputPath(`${step}-${width}.png`),
      });
      const audit = await new AxeBuilder({ page })
        .include(".onboarding-flow__canvas")
        .analyze();
      expect(audit.violations).toEqual([]);
    });
  }
}

test("live sync shows completed, active, and queued projects without claiming all are synced", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page, { step: "syncing", sample: true, partialSync: true });
  await expect(
    page.getByRole("dialog", { name: "Syncing your projects", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(
    page.getByText("1 of 3 projects synced", { exact: true }),
  ).toBeVisible();
  const rows = page.locator(
    ".onboarding-flow__live-sync .onboarding-flow__sync-status > div",
  );
  await expect(rows).toHaveText([
    "OrkaSynced",
    "NimbusSyncing",
    "ZephyrQueued",
  ]);
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("partial-sync-reference.png"),
  });
  await page.getByRole("button", { name: "Open Orka", exact: true }).click();
  expect(
    (await calls(page)).some((call) => call.args.action === "batch-sync"),
  ).toBe(false);
});

test("folder access uses the native picker and leaves the readable selections intact", async ({
  page,
}) => {
  await fixture(page, { step: "discover", sample: true, blocked: true });
  await page
    .getByRole("button", { name: "Find my projects", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Some folders need access" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Give access", exact: true }).click();
  await expect(
    page.getByText("1 of 3 selected", { exact: true }),
  ).toBeVisible();
  const pickers = await page.evaluate(() => (window as any).onboardingPickers);
  expect(pickers[0]).toMatchObject({
    directory: true,
    defaultPath: "/Users/fixture/Developer/zephyr",
  });
  expect((await calls(page)).some((c) => c.args.action === "batch-sync")).toBe(
    false,
  );
});

test("a denied background service returns to the confirmation and skips directly to invites", async ({
  page,
}, info) => {
  await fixture(page, { step: "background", backgroundFailure: true });
  await page
    .getByRole("button", { name: "Enable background sync", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Background sync is off" }),
  ).toBeVisible();
  await page
    .getByRole("button", { name: "Open System Settings", exact: true })
    .click();
  expect(
    (await calls(page)).some(
      (c) => c.args.action === "open-settings" && c.args.input.kind === "login",
    ),
  ).toBe(true);
  await page
    .getByRole("button", { name: "Back to setup", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toContainText("Keep projects synced");
  await page.getByRole("button", { name: "Not now", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Invite teammates", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: /^Set up (Claude Code|Codex)$/ }),
  ).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("background-recovery-invites.png"),
  });
});

for (const step of ["finish-setup", "claude", "codex"])
  test(`saved ${step} continues to invites without tool setup`, async ({
    page,
  }) => {
    await fixture(page, { step });
    await expect(
      page.getByRole("heading", { name: "Invite teammates", exact: true }),
    ).toBeVisible();
    expect(
      (await calls(page)).some((c) => c.args.action === "setup-status"),
    ).toBe(false);
    await page.reload();
    await expect(
      page.getByRole("heading", { name: "Invite teammates", exact: true }),
    ).toBeVisible();
  });

test("an uninstalled app explains the manual move and checks again without copying or relaunching", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1160, height: 800 });
  await fixture(page, { location: false });
  await expect(
    page.getByRole("heading", { name: "Move Thencee to Applications" }),
  ).toBeFocused();
  await expect(
    page.getByText("Quit Thencee, drag it into Applications, then reopen it."),
  ).toBeVisible();
  await expect(page.getByText("~/Applications")).toBeVisible();
  await page.getByRole("button", { name: "Check again" }).click();
  await expect(page.getByRole("alert")).toHaveText(
    "Open the copy in Applications, then check again.",
  );
  expect(
    (await calls(page)).some((c) =>
      /move|relaunch|open-installed/.test(c.args.action ?? ""),
    ),
  ).toBe(false);
});

test("fetching uses the Figma progress overlay and can finish without a fake percentage", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await fixture(page, { step: "discover", pauseDiscovery: true });
  await page
    .getByRole("button", { name: "Find my projects", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toContainText(
    "Fetching your projects",
  );
  const modal = await page.getByRole("dialog").boundingBox();
  expect(modal).toMatchObject({ x: 535, y: 133 });
  expect(modal?.width).toBe(370);
  expect(modal?.height).toBe(206);
  await expect(page.getByRole("progressbar")).not.toHaveAttribute(
    "aria-valuenow",
  );
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("fetching.png"),
  });
  await page.evaluate(() => (window as any).resolveDiscovery());
  await expect(
    page.getByText("0 of 7 selected", { exact: true }),
  ).toBeVisible();
});

test("a restored list drops projects whose folder no longer exists", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    staleRows: ["/Users/fixture/.t3/worktrees/orka/removed"],
    missingFolderPaths: ["/Users/fixture/.t3/worktrees/orka/removed"],
    goneFolderPicks: ["/Users/fixture/Developer/gone"],
  });
  await expect(
    page.getByText("7 of 7 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("/Users/fixture/Developer/gone")).toHaveCount(0);
  await expect(
    page.getByText("/Users/fixture/.t3/worktrees/orka/removed"),
  ).toHaveCount(0);
});

test("a verified live worktree moves its selection to its main repository", async ({
  page,
}) => {
  const checkout = "/Users/fixture/.t3/worktrees/orka/feature";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka", "Nimbus"],
    unselected: [0],
    staleRows: [checkout],
    worktreePaths: { Orka: [checkout] },
    linkedWorktreePaths: { Orka: [checkout] },
  });
  await expect(
    page.getByText("2 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: "~/Developer/orka" })
      .getByRole("checkbox"),
  ).toBeChecked();
});

test("a live worktree stays selected when its main repository is unreadable", async ({
  page,
}) => {
  const checkout = "/Users/fixture/.t3/worktrees/orka/feature";
  await fixture(page, {
    step: "select",
    projectNames: ["Nimbus", "Zephyr", "Orka"],
    unselected: [0, 1, 2],
    blocked: true,
    staleRows: [checkout],
    worktreePaths: { Orka: [checkout] },
    linkedWorktreePaths: { Orka: [checkout] },
  });
  await expect
    .poll(async () =>
      (await calls(page)).some(
        (call) =>
          call.args.action === "check-discovered-folders" &&
          call.args.input.paths.includes(checkout),
      ),
    )
    .toBe(true);
  await expect(
    page.getByText("1 of 4 selected", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: checkout })
      .getByRole("checkbox"),
  ).toBeChecked();
});

test("a restored T3 pick stays visible without selecting a same-named repo", async ({
  page,
}) => {
  const path = "/Users/fixture/.t3/worktrees/orka/feature";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    unselected: [0],
    staleRows: [path],
    unknownFolderPaths: [path],
  });
  for (const reload of [false, true]) {
    if (reload) await page.reload();
    await expect(
      page.getByRole("heading", { name: "Some folders need access" }),
    ).toBeVisible();
    await expect(page.getByText(path, { exact: true })).toBeVisible();
  }
  await page
    .getByRole("button", { name: "Review projects", exact: true })
    .click();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: "~/Developer/orka" })
      .getByRole("checkbox"),
  ).not.toBeChecked();
});

test("a saved T3 selection survives temporary loss of access and historical attribution", async ({
  page,
}) => {
  const checkout =
    "/Users/fixture/.t3/worktrees/orka/feature-with-a-long-checkout-name";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    unselected: [0],
    staleRows: [checkout],
    unknownFolderPaths: [checkout],
    worktreePaths: { Orka: [checkout] },
  });
  await expect(
    page.getByRole("heading", { name: "Some folders need access" }),
  ).toBeVisible();
  await expect(page.getByText(checkout, { exact: true })).toBeVisible();
  await expect
    .poll(
      async () =>
        (await calls(page))
          .filter((call) => call.args.action === "checkpoint")
          .at(-1)?.args.input.selected,
    )
    .toEqual([checkout]);
  await page
    .getByRole("button", { name: "Review projects", exact: true })
    .click();
  await expect(
    page.getByRole("button", { name: "Proceed", exact: true }),
  ).toBeDisabled();

  await page.evaluate(
    (path) => sessionStorage.setItem("restored-folder-access", path),
    checkout,
  );
  await page.reload();
  await expect(
    page.getByText("1 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: checkout })
      .getByRole("checkbox"),
  ).toBeChecked();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: "~/Developer/orka" })
      .getByRole("checkbox"),
  ).not.toBeChecked();
});

test("review and sync use only readable choices while the discovery draft retains unavailable folders", async ({
  page,
}) => {
  const unavailable = "/Volumes/Offline/project";
  const readable = "/Users/fixture/Developer/orka";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    blockedFolderPicks: [unavailable],
    pauseSync: true,
  });
  await page
    .getByRole("button", { name: "Review projects", exact: true })
    .click();
  await expect(
    page.getByText("1 of 2 selected", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  const start = page.getByRole("button", {
    name: "Start Syncing",
    exact: true,
  });
  await expect(start).toBeEnabled();

  const history = await calls(page);
  expect(
    history.filter((call) => call.args.action === "review").at(-1)?.args.input
      .paths,
  ).toEqual([readable]);
  expect(
    history.filter((call) => call.args.action === "checkpoint").at(-1)?.args
      .input.selected,
  ).toEqual([readable, unavailable]);
  await start.click();
  await expect
    .poll(
      async () =>
        (await calls(page))
          .filter((call) => call.args.action === "checkpoint")
          .at(-1)?.args.input,
    )
    .toMatchObject({ step: "syncing", selected: [readable] });
});

for (const complete of [true, false]) {
  test(`a confirmed missing T3 checkout ${complete ? "can fold with complete attribution" : "does not fold with truncated attribution"}`, async ({
    page,
  }) => {
    const checkout = "/Users/fixture/.t3/worktrees/orka/deleted";
    await fixture(page, {
      step: "select",
      projectNames: ["Orka"],
      unselected: [0],
      staleRows: [checkout],
      missingFolderPaths: [checkout],
      worktreePaths: { Orka: [checkout] },
      historyTruncated: !complete,
    });
    await expect(page.getByText(checkout, { exact: true })).toHaveCount(0);
    const repository = page.getByRole("checkbox");
    if (complete) await expect(repository).toBeChecked();
    else await expect(repository).not.toBeChecked();
    await expect
      .poll(async () =>
        (await calls(page)).some(
          (call) =>
            call.args.action === "check-discovered-folders" &&
            call.args.input.paths.includes(checkout),
        ),
      )
      .toBe(true);
  });
}

test("a background scan keeps a saved checkout selected during the scan", async ({
  page,
}) => {
  const checkout = "/Users/fixture/.t3/worktrees/orka/feature";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    unselected: [0],
    staleRows: [checkout],
    unselectedStaleRows: [checkout],
    pauseDiscovery: true,
  });
  await page.waitForFunction(() => "resolveDiscovery" in window);
  const checkbox = page
    .locator(".onboarding-flow__project", { hasText: checkout })
    .getByRole("checkbox");
  await checkbox.check();
  await expect
    .poll(
      async () =>
        (await calls(page))
          .filter((call) => call.args.action === "checkpoint")
          .at(-1)?.args.input.selected,
    )
    .toEqual([checkout]);

  await page.evaluate(() => (window as any).resolveDiscovery());
  await expect(checkbox).toBeChecked();
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await expect
    .poll(
      async () =>
        (await calls(page)).find((call) => call.args.action === "review")?.args
          .input.paths,
    )
    .toEqual([checkout]);
});

test("a restored readable T3 worktree keeps its own selection", async ({
  page,
}) => {
  const path = "/Users/fixture/.t3/worktrees/orka/feature";
  const stale = "/Users/fixture/Developer/stale";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    unselected: [0],
    staleRows: [path, stale],
  });
  await expect(page.getByText(stale, { exact: true })).toHaveCount(0);
  await expect(
    page.getByText("1 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: path })
      .getByRole("checkbox"),
  ).toBeChecked();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: "~/Developer/orka" })
      .getByRole("checkbox"),
  ).not.toBeChecked();
});

test("adding a folder works when coding history is unreadable", async ({
  page,
}) => {
  await fixture(page, {
    step: "access-error",
    historyDenied: true,
    pickFolders: [
      "/Users/fixture/Elsewhere/atlas",
      "/Users/fixture/Elsewhere/beacon",
    ],
  });
  await page
    .getByRole("button", { name: "Choose another folder", exact: true })
    .click();
  await expect(
    page.getByText("1 of 1 selected", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Add more", exact: true }).click();
  await expect(
    page.getByText("2 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("/Users/fixture/Elsewhere/beacon")).toBeVisible();
});

test("adding a folder keeps saved history rows when history became unreadable", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    historyDenied: true,
    pickFolders: ["/Users/fixture/Elsewhere/atlas"],
  });
  await page.getByRole("button", { name: "Add more", exact: true }).click();
  await expect(
    page.getByText("8 of 8 selected", { exact: true }),
  ).toBeVisible();
});

test("a background rescan never overwrites folders added while it ran", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    savedPicks: ["/Users/fixture/Elsewhere/kept"],
    pickFolders: ["/Users/fixture/Elsewhere/atlas"],
    pauseFirstRecheck: true,
  });
  await page.waitForFunction(() => "resolveRecheck" in window);
  await page.getByRole("button", { name: "Add more", exact: true }).click();
  await expect(
    page.getByText("9 of 9 selected", { exact: true }),
  ).toBeVisible();
  await page.evaluate(async () => {
    (window as any).resolveRecheck();
    await new Promise((resolve) => setTimeout(resolve, 200));
  });
  await expect(
    page.getByText("9 of 9 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("/Users/fixture/Elsewhere/atlas")).toBeVisible();
});

test("a restored list from an older version keeps its picked folders", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    folder: "/Users/fixture/Elsewhere/legacy",
    legacyPicks: ["/Users/fixture/Elsewhere/legacy"],
  });
  await expect
    .poll(async () =>
      (await calls(page)).some(
        (c) =>
          c.args.action === "check-discovered-folders" &&
          c.args.input.paths.includes("/Users/fixture/Elsewhere/legacy"),
      ),
    )
    .toBe(true);
  await page.evaluate(() => new Promise((resolve) => setTimeout(resolve, 200)));
  await expect(
    page.getByText("8 of 8 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("/Users/fixture/Elsewhere/legacy")).toBeVisible();
});

for (const multiFolder of [false, true]) {
  test(`v0.3.15 ${multiFolder ? "multi-folder picks" : "parent folder picks"} keep their repo selections after a complete rescan`, async ({
    page,
  }) => {
    const folder = "/Users/fixture/Elsewhere/workspace";
    const child = `${folder}/atlas`;
    const second = multiFolder
      ? "/Users/fixture/OtherWorkspace/beacon"
      : `${folder}/beacon`;
    const stale = `${folder}-old/removed`;
    await fixture(page, {
      step: "select",
      projectNames: ["Orka"],
      unselected: [0],
      folder,
      legacyPicks: multiFolder ? [child, second] : [child],
      staleRows: multiFolder ? [stale] : [second, stale],
    });
    await expect(page.getByText(stale, { exact: true })).toHaveCount(0);
    await expect(
      page.getByText("2 of 3 selected", { exact: true }),
    ).toBeVisible();
    for (const path of [child, second])
      await expect(
        page
          .locator(".onboarding-flow__project", { hasText: path })
          .getByRole("checkbox"),
      ).toBeChecked();
    await expect
      .poll(async () =>
        (await calls(page))
          .filter((call) => call.args.action === "checkpoint")
          .at(-1)
          ?.args.input.projects.filter(
            (row: { folderPick?: boolean }) => row.folderPick,
          )
          .map((row: { path: string }) => row.path)
          .sort(),
      )
      .toEqual([child, second].sort());
  });
}

for (const marked of [false, true]) {
  test(`a restored ${marked ? "marked" : "legacy"} pick does not keep stale history`, async ({
    page,
  }) => {
    const picked = "/Users/fixture/Elsewhere/picked";
    const stale = "/Users/fixture/Developer/stale";
    await fixture(page, {
      step: "select",
      projectNames: ["Orka"],
      folder: picked,
      staleRows: [stale],
      ...(marked ? { savedPicks: [picked] } : { legacyPicks: [picked] }),
    });
    await expect(
      page.getByText("2 of 2 selected", { exact: true }),
    ).toBeVisible();
    await expect(page.getByText(picked, { exact: true })).toBeVisible();
    await expect(page.getByText(stale, { exact: true })).toHaveCount(0);
  });
}

test("a restored list that empties moves to the empty step", async ({
  page,
}) => {
  await fixture(page, { step: "select", empty: true });
  await expect(
    page.getByRole("heading", { name: "No projects found", exact: true }),
  ).toBeVisible();
});

test("a restored list saves folders that became readable", async ({ page }) => {
  await fixture(page, { step: "partial-access", restoredUnreadable: [2] });
  await expect(
    page.getByText("7 of 7 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("Needs access", { exact: true })).toHaveCount(0);
});

test("selected Claude and Codex worktrees move to their main repository", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    projectNames: ["Orka", "Nimbus", "Zephyr"],
    unselected: [1, 2],
    staleSelection: [
      "/Users/fixture/.codex/worktrees/a1b2/nimbus",
      "/Users/fixture/Developer/zephyr/.claude/worktrees/fix-menu",
    ],
    worktreePaths: {
      Nimbus: ["/Users/fixture/.codex/worktrees/a1b2/nimbus"],
      Zephyr: ["/Users/fixture/Developer/zephyr/.claude/worktrees/fix-menu"],
    },
  });
  for (const path of ["~/Developer/nimbus", "~/Developer/zephyr"])
    await expect(
      page
        .locator(".onboarding-flow__project", { hasText: path })
        .getByRole("checkbox"),
    ).toBeChecked();
});

test("a restored empty draft shows projects found by the background scan", async ({
  page,
}) => {
  await fixture(page, { step: "empty", projectNames: ["Orka", "Nimbus"] });
  await expect(
    page.getByText("0 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect
    .poll(
      async () =>
        (await calls(page))
          .filter((call) => call.args.action === "checkpoint")
          .at(-1)?.args.input.step,
    )
    .toBe("select");
});

for (const append of [false, true]) {
  test(`a folder shared by picks and history keeps its pick after ${append ? "Add more" : "restore"}`, async ({
    page,
  }) => {
    const picked = "/Users/fixture/Developer/orka";
    const extra = "/Users/fixture/Developer/extra";
    await fixture(page, {
      step: "select",
      projectNames: ["Orka", "Nimbus"],
      savedPicks: [picked, "/Users/fixture/Elsewhere/another"],
      pickFolders: [extra],
      ...(append
        ? { pauseDiscovery: true }
        : { staleRows: ["/Users/fixture/Developer/stale"] }),
    });
    if (append) {
      await page.getByRole("button", { name: "Add more", exact: true }).click();
      await page.waitForFunction(
        () =>
          (window as any).onboardingCalls.filter(
            (call: any) =>
              call.args?.action === "discover" && !call.args.input.path,
          ).length === 2,
      );
      await page.evaluate(() => (window as any).resolveDiscovery());
      await expect(page.getByText(extra, { exact: true })).toBeVisible();
    }
    await expect
      .poll(
        async () =>
          (await calls(page))
            .filter((call) => call.args.action === "checkpoint")
            .at(-1)
            ?.args.input.projects.find(
              (row: { path: string }) => row.path === picked,
            )?.folderPick,
      )
      .toBe(true);
    await page.evaluate(
      (path) => sessionStorage.setItem("omit-project-from-history", path),
      picked,
    );
    await page.reload();
    if (append) {
      await page.waitForFunction(() => "resolveDiscovery" in window);
      await page.evaluate(() => (window as any).resolveDiscovery());
    }
    await expect
      .poll(async () =>
        (await calls(page)).some(
          (call) =>
            call.args.action === "check-discovered-folders" &&
            call.args.input.paths.includes(picked),
        ),
      )
      .toBe(true);
    await expect(
      page.getByText("~/Developer/orka", { exact: true }),
    ).toBeVisible();
  });
}

test("a rescan write and a user's next checkbox edit persist in order", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    projectNames: ["Orka", "Nimbus"],
    staleRows: ["/Users/fixture/Developer/stale"],
    pauseCheckpoints: true,
  });
  await page.waitForFunction(
    () => (window as any).checkpointControls.pending.length === 1,
  );
  const checkbox = page
    .locator(".onboarding-flow__project", { hasText: "~/Developer/orka" })
    .getByRole("checkbox");
  await checkbox.uncheck();
  await page.evaluate(() => (window as any).checkpointControls.release());
  await expect
    .poll(async () =>
      page.evaluate(
        () =>
          JSON.parse(sessionStorage.getItem("onboarding-draft") ?? "{}")
            .selected,
      ),
    )
    .toEqual(["/Users/fixture/Developer/nimbus"]);
  await expect(checkbox).not.toBeChecked();
  await expect(
    page.getByText("1 of 2 selected", { exact: true }),
  ).toBeVisible();
});

test("a stale Codex worktree does not select an unverified same-named repo", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    projectNames: ["Nimbus"],
    unselected: [0],
    staleRows: ["/Users/fixture/.codex/worktrees/a1b2/nimbus"],
  });
  await expect(
    page.getByText("0 of 1 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByRole("checkbox")).not.toBeChecked();
});

test("a restored pick with unavailable access stays in folder recovery", async ({
  page,
}) => {
  const path = "/Volumes/Offline/project";
  await fixture(page, {
    step: "select",
    projectNames: ["Orka"],
    blockedFolderPicks: [path],
  });
  await expect(
    page.getByRole("heading", { name: "Some folders need access" }),
  ).toBeVisible();
  await expect(page.getByText(path, { exact: true })).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Give access", exact: true }),
  ).toBeEnabled();
});

test("an incomplete history rescan keeps confirmed folders and removes missing ones", async ({
  page,
}) => {
  const existing = "/Users/fixture/Developer/still-here";
  const deleted = "/Users/fixture/Developer/deleted";
  await fixture(page, {
    step: "partial-access",
    projectNames: ["Orka"],
    staleRows: [existing, deleted],
    restoredUnreadable: [0],
    missingFolderPaths: [deleted],
    historyIncomplete: true,
  });
  await expect(
    page.getByText("2 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText(existing, { exact: true })).toBeVisible();
  await expect(page.getByText(deleted, { exact: true })).toHaveCount(0);
});

test("an incomplete rescan keeps a readable saved worktree instead of folding its selection", async ({
  page,
}) => {
  const path = "/Users/fixture/.t3/worktrees/orka/feature";
  await fixture(page, {
    step: "partial-access",
    projectNames: ["Orka"],
    unselected: [0],
    restoredUnreadable: [0],
    staleRows: [path],
    worktreePaths: { Orka: [path] },
    historyIncomplete: true,
  });
  await expect(
    page.getByText("1 of 2 selected", { exact: true }),
  ).toBeVisible();
  await expect(
    page
      .locator(".onboarding-flow__project", { hasText: path })
      .getByRole("checkbox"),
  ).toBeChecked();
});

test("an incomplete rescan excludes saved loose chats and retains manual picks", async ({
  page,
}) => {
  const looseChat = "/Users/fixture/Documents/Codex/loose-chat";
  const pickedChat = "/Users/fixture/Documents/Codex/manual-pick";
  await fixture(page, {
    step: "partial-access",
    projectNames: ["Orka"],
    staleRows: [looseChat],
    savedPicks: [pickedChat],
    restoredUnreadable: [0],
    excludedHistoryPaths: [looseChat, pickedChat],
    historyIncomplete: true,
  });
  await expect(
    page.getByRole("heading", { name: "Add Project" }),
  ).toBeVisible();
  await expect(page.getByText(looseChat, { exact: true })).toHaveCount(0);
  await expect(page.getByText(pickedChat, { exact: true })).toBeVisible();
  await expect(
    page.getByText("2 of 2 selected", { exact: true }),
  ).toBeVisible();
});

test("an acknowledged access issue stays on the restored selection step", async ({
  page,
}) => {
  await fixture(page, {
    step: "select",
    sample: true,
    blocked: true,
  });
  await expect(
    page.getByText("2 of 3 selected", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("Needs access", { exact: true })).toBeVisible();
  await expect(page.getByRole("checkbox").nth(2)).toBeDisabled();
});

test("finding projects lists them newest first with their activity", async ({
  page,
}, info) => {
  await fixture(page, {
    step: "discover",
    reverseRank: true,
    repositories: { Orka: "quaylabshq/orka" },
  });
  await page
    .getByRole("button", { name: "Find my projects", exact: true })
    .click();
  const rows = page.locator(".onboarding-flow__project");
  // Aether has the highest relevance but the oldest activity.
  await expect(rows.locator("strong").first()).toHaveText("quaylabshq/orka");
  await expect(rows.locator("strong").last()).toHaveText("Aether");
  await expect(rows.first().locator("small")).toHaveText("~/Developer/orka");
  await expect(rows.first().locator(".onboarding-flow__activity")).toHaveText(
    "48 sessions1h ago",
  );
  await expect(rows.nth(1).locator(".onboarding-flow__activity")).toHaveText(
    "43 sessions1d ago",
  );
  await expect(rows.first().locator("time")).toHaveAttribute(
    "title",
    /^Last active /,
  );
  await page
    .getByRole("searchbox", { name: "Search projects" })
    .fill("quaylabs");
  await expect(rows).toHaveCount(1);
  await page.getByRole("searchbox", { name: "Search projects" }).fill("");
  await page.screenshot({ path: info.outputPath("recent-projects.png") });
});

test("an invalid activity date leaves the project selectable after dated rows", async ({
  page,
}) => {
  await fixture(page, {
    step: "discover",
    sample: true,
    activity: {
      Orka: {
        lastActiveAt: 1_795_000_000_000_000_000,
        sessions: 48,
        sessionsPartial: false,
      },
    },
  });
  await page.getByRole("button", { name: "Find my projects" }).click();
  const rows = page.locator(".onboarding-flow__project");
  await expect(rows.locator("strong")).toHaveText(["Nimbus", "Zephyr", "Orka"]);
  const undated = rows.last();
  await expect(undated.locator("time")).toHaveCount(0);
  await expect(undated.getByText("48 sessions", { exact: true })).toBeVisible();
  await undated.getByRole("checkbox").check();
  await expect(page.getByRole("button", { name: "Proceed" })).toBeEnabled();
});

test("returning from a saved review sorts rows by activity and preserves choices", async ({
  page,
}) => {
  await fixture(page, {
    step: "review",
    sample: true,
    unselected: [1],
    activity: { Orka: { lastActiveAt: 1 } },
  });
  await page.getByRole("button", { name: "Back", exact: true }).click();
  const rows = page.locator(".onboarding-flow__project");
  await expect(rows.locator("strong")).toHaveText(["Nimbus", "Zephyr", "Orka"]);
  await expect(rows.first().getByRole("checkbox")).not.toBeChecked();
  await expect(rows.last().getByRole("checkbox")).toBeChecked();
});

test("bounded session counts are labeled as lower bounds", async ({ page }) => {
  await fixture(page, {
    step: "discover",
    sample: true,
    historyTruncated: true,
    activity: { Orka: { sessions: 1000, sessionsPartial: true } },
  });
  await page.getByRole("button", { name: "Find my projects" }).click();
  await expect(page.getByText("1000+ sessions", { exact: true })).toBeVisible();
});

test("a saved review with legacy activity distinguishes absent counts from unverified counts", async ({
  page,
}) => {
  await fixture(page, {
    step: "review",
    projectNames: ["Orka", "Nimbus"],
    activity: { Orka: {}, Nimbus: { sessions: 9 } },
  });
  await page.getByRole("button", { name: "Back", exact: true }).click();
  const rows = page.locator(".onboarding-flow__project");
  await expect(rows.locator("strong")).toHaveText(["Orka", "Nimbus"]);
  await expect(rows.first().locator(".onboarding-flow__activity")).toHaveCount(
    0,
  );
  await expect(rows.first().getByRole("checkbox")).toBeChecked();
  await expect(
    rows.last().getByText("9+ sessions", { exact: true }),
  ).toBeVisible();
});

for (const width of [900, 1160]) {
  test(`long repository names leave room for source badges and activity at ${width}px`, async ({
    page,
  }) => {
    const repository =
      "payments-infrastructure/documentation_management_portal_service";
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await fixture(page, { step: "select", repositories: { Orka: repository } });
    const row = page.locator(".onboarding-flow__project").first();
    const name = row.locator("strong");
    await expect(name).toHaveText(repository);
    await expect(name).toHaveAttribute("title", repository);
    await page.evaluate(() => document.fonts.ready);
    const clipped = await name.evaluate((el) => ({
      overflow: getComputedStyle(el).overflowX,
      textOverflow: getComputedStyle(el).textOverflow,
      truncated: el.scrollWidth > el.clientWidth,
    }));
    expect(clipped).toEqual({
      overflow: "hidden",
      textOverflow: "ellipsis",
      truncated: true,
    });
    const bounds = await name.boundingBox();
    const badges = await row.locator(".onboarding-flow__tools").boundingBox();
    const activity = await row
      .locator(".onboarding-flow__activity")
      .boundingBox();
    expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(badges!.x);
    expect(badges!.x + badges!.width).toBeLessThanOrEqual(activity!.x);
  });
}

test("ambiguous cloud matches require a project choice before sync", async ({
  page,
}, info) => {
  await fixture(page, { step: "select", ambiguous: true });
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Start Syncing", exact: true }),
  ).toBeDisabled();
  await page
    .getByRole("combobox", { name: "Connect Orka to project", exact: true })
    .click();
  await page
    .getByRole("option", { name: "Team Orka · Member", exact: true })
    .click();
  await expect(
    page.getByRole("button", { name: "Start Syncing", exact: true }),
  ).toBeEnabled();
  await setSharingMode(
    page.getByRole("combobox", { name: "Sessions sharing", exact: true }),
    false,
  );
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  await expect(
    page.getByRole("combobox", {
      name: "Connect Orka to project",
      exact: true,
    }),
  ).toContainText("Team Orka · Member");
  await expect(
    page.getByRole("combobox", { name: "Sessions sharing", exact: true }),
  ).toContainText("Only when asked");
  await expect(
    page.getByRole("button", { name: "Start Syncing", exact: true }),
  ).toBeEnabled();
  const lastCheckpoint = (await calls(page))
    .filter((call) => call.args.action === "checkpoint")
    .at(-1);
  expect(
    lastCheckpoint?.args.input.choices["/Users/fixture/Developer/orka"],
  ).toBe("existing-2");
  expect(
    (await calls(page)).some((call) => call.args.action === "batch-sync"),
  ).toBe(false);
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("ambiguous-match.png"),
  });
});

for (const width of [1440, 900]) {
  test(`legacy projects require explicit project and repository choices at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 900 });
    await fixture(page, {
      step: "select",
      legacyMatch: true,
      projectNames: ["Orka"],
    });
    await page.getByRole("button", { name: "Proceed", exact: true }).click();
    const start = page.getByRole("button", {
      name: "Start Syncing",
      exact: true,
    });
    const project = page.getByRole("combobox", {
      name: "Connect Orka to project",
      exact: true,
    });
    await expect(project).toContainText("Choose an Orka project");
    await expect(start).toBeDisabled();
    await project.click();
    await page
      .getByRole("option", { name: "Existing Orka · Owner", exact: true })
      .click();
    const source = page.getByRole("combobox", {
      name: "Repository for Orka",
      exact: true,
    });
    await expect(source).toContainText("Choose a repository");
    await expect(start).toBeDisabled();
    await source.click();
    await page.getByRole("option", { name: "Backend", exact: true }).click();
    await expect(start).toBeEnabled();
    await page.getByRole("button", { name: "Back", exact: true }).click();
    await page.getByRole("button", { name: "Proceed", exact: true }).click();
    await expect(project).toContainText("Existing Orka · Owner");
    await expect(source).toContainText("Backend");
    await expect(start).toBeEnabled();
    const saved = (await calls(page))
      .filter((call) => call.args.action === "checkpoint")
      .at(-1)?.args.input;
    expect(saved.sourceChoices["/Users/fixture/Developer/orka"]).toBe(
      "backend",
    );
    await start.scrollIntoViewIfNeeded();
    const bounds = await start.boundingBox();
    expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(
      width === 900 ? 640 : 900,
    );
    await page.screenshot({
      path: info.outputPath("legacy-source-choice.png"),
    });
    await project.click();
    await page
      .getByRole("option", { name: "Create a separate project", exact: true })
      .click();
    await expect(source).toHaveCount(0);
    await expect(start).toBeEnabled();
    await project.click();
    await page
      .getByRole("option", { name: "Existing Orka · Owner", exact: true })
      .click();
    await expect(source).toContainText("Choose a repository");
    await expect(start).toBeDisabled();
    expect(
      (await calls(page)).some((call) => call.args.action === "batch-sync"),
    ).toBe(false);
  });
}

test("email invites are primary during onboarding", async ({ page }) => {
  await fixture(page, {
    step: "invite",
    emailInvites: true,
    projectNames: ["Orka"],
  });
  await page
    .getByRole("button", { name: "Invite teammate", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await expect(dialog.getByLabel("Email address")).toBeVisible();
  await dialog.getByLabel("Email address").fill("teammate@example.com");
  await dialog
    .getByRole("button", { name: "Send invite", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toContainText(
    "Invite sent to teammate@example.com",
  );
  expect(
    (await calls(page)).filter((call) => call.args.action === "invite"),
  ).toHaveLength(1);
  expect(
    await page.evaluate(() => (window as any).onboardingClipboard),
  ).toEqual([]);
  await dialog.getByRole("button", { name: "Done", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Open Orka", exact: true }),
  ).toBeEnabled();
});

test("onboarding invites ask for each teammate’s role", async ({ page }) => {
  await fixture(page, {
    step: "invite",
    emailInvites: true,
    knowledgeRoles: true,
    projectNames: ["Orka"],
  });
  await page
    .getByRole("button", { name: "Invite teammate", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await dialog.getByLabel("Email address").fill("teammate@example.com");
  const send = dialog.getByRole("button", { name: "Send invite", exact: true });
  await expect(send).toBeDisabled();
  await dialog.getByRole("combobox", { name: "Role", exact: true }).click();
  await page
    .getByRole("option", { name: "Contributor: can publish to the team" })
    .click();
  await send.click();
  await expect(dialog.getByRole("status")).toContainText(
    "Invite sent to teammate@example.com",
  );
  expect(
    (await calls(page))
      .filter((call) => call.args.action === "invite")
      .map((call) => call.args.input.knowledgeRole),
  ).toEqual(["contributor"]);
});

test("pending invite blocks closing and duplicate submissions", async ({
  page,
}) => {
  await fixture(page, {
    step: "invite",
    pauseInvites: true,
    projectNames: ["Orka"],
  });
  await page
    .getByRole("button", { name: "Invite teammate", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  const copy = dialog.getByRole("button", {
    name: "Copy invite link",
    exact: true,
  });
  await copy.click();
  await expect(dialog.locator("form")).toHaveAttribute("aria-busy", "true");
  await expect(
    dialog.getByRole("button", { name: "Done", exact: true }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  await dialog.locator('button[type="submit"]').dispatchEvent("click");
  expect(
    (await calls(page)).filter((call) => call.args.action === "invite"),
  ).toHaveLength(1);
  await page.evaluate(() => (window as any).inviteControls.release());
  await expect(dialog.getByRole("status")).toContainText("Link copied.");
});

test("clipboard failure retries the same invite instead of creating another", async ({
  page,
}) => {
  await fixture(page, {
    step: "invite",
    clipboardFailure: true,
    projectNames: ["Orka"],
  });
  await page
    .getByRole("button", { name: "Invite teammate", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Invite member" });
  await dialog
    .getByRole("button", { name: "Copy invite link", exact: true })
    .click();
  await expect(dialog.getByRole("alert")).toContainText("Couldn’t copy");
  await expect(dialog.getByLabel("Invite link")).toHaveValue(
    "https://cloud.example.test/join/token-1",
  );
  await dialog
    .getByRole("button", { name: "Copy invite link", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toContainText("Link copied.");
  expect(
    (await calls(page)).filter((call) => call.args.action === "invite"),
  ).toHaveLength(1);
});

test("background registration succeeds directly into invites without tool setup", async ({
  page,
}) => {
  await fixture(page, { step: "background" });
  await page
    .getByRole("button", { name: "Enable background sync", exact: true })
    .click();
  await expect(
    page.getByRole("heading", { name: "Invite teammates", exact: true }),
  ).toBeVisible();
  expect(
    (await calls(page)).find((c) => c.command === "background_agent")?.args,
  ).toEqual({ enabled: true });
});

test("a test-build restriction stays in the modal without blaming System Settings", async ({
  page,
}) => {
  await fixture(page, {
    step: "background",
    backgroundError:
      "Background sync can’t be enabled in this test build. Choose Not now to continue.",
  });
  await page
    .getByRole("button", { name: "Enable background sync", exact: true })
    .click();
  await expect(page.getByRole("dialog")).toContainText(
    "can’t be enabled in this test build",
  );
  await expect(
    page.getByRole("heading", { name: "Background sync is off" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Not now", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Invite teammates", exact: true }),
  ).toBeVisible();
});

test("first sync automatically offers background sync and skips it when already enabled", async ({
  page,
  context,
}) => {
  await fixture(page, { step: "ready" });
  await expect(
    page.getByRole("dialog", { name: "Keep projects synced" }),
  ).toBeVisible();
  const enabled = await context.newPage();
  await fixture(enabled, { step: "ready", background: true });
  await expect(
    enabled.getByRole("heading", { name: "Invite teammates", exact: true }),
  ).toBeVisible();
  await expect(enabled.getByRole("dialog")).toHaveCount(0);
  await enabled.close();
});

for (const width of [1440, 900])
  test(`background confirmation matches Figma at ${width}px`, async ({
    page,
  }, info) => {
    const height = width === 900 ? 640 : 900;
    await page.setViewportSize({ width, height });
    await fixture(page, { step: "background" });
    await page.evaluate(() => document.fonts.ready);
    const minTop = Math.min(102, Math.max(24, (height - 442) / 2));
    const modal = page.getByRole("dialog");
    await expect(modal).toBeVisible();
    expect(await modal.boundingBox()).toMatchObject({
      x: (width - 420) / 2,
      y: minTop,
      width: 420,
      height: 442,
    });
    await expect(modal).toHaveCSS("border-radius", "20px");
    await expect(modal).toHaveCSS(
      "border-top-color",
      "rgba(255, 255, 255, 0.08)",
    );
    await expect(modal.getByRole("heading")).toHaveCSS("font-size", "20px");
    await expect(
      modal.getByRole("button", {
        name: "Enable background sync",
        exact: true,
      }),
    ).toHaveCSS("background-color", "rgb(242, 238, 235)");
    const illustration = modal.locator(
      ".onboarding-flow__background-illustration",
    );
    await expect(illustration).toHaveJSProperty("naturalWidth", 836);
    await expect(illustration).toHaveJSProperty("naturalHeight", 464);
    expect(await illustration.boundingBox()).toMatchObject({
      width: 418,
      height: 232,
    });
    const buttons = await modal.getByRole("button").all();
    await expect(buttons[0]).toHaveText("Enable background sync");
    await expect(buttons[1]).toHaveText("Not now");
    for (const button of buttons)
      expect(await button.boundingBox()).toMatchObject({
        width: 372,
        height: 40,
      });
    await page.screenshot({ path: info.outputPath(`background-${width}.png`) });
    await page.keyboard.press("Escape");
    await expect(
      page.getByRole("heading", { name: "Invite teammates", exact: true }),
    ).toBeVisible();
  });

for (const width of [1440, 900])
  test(`the two-project invite layout matches Figma at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 1440 ? 900 : 640 });
    await fixture(page, { step: "invite", projectNames: ["Zephyr", "Quasar"] });
    await expect(
      page.getByRole("button", { name: "Invite teammate", exact: true }),
    ).toHaveCount(2);
    await expect(
      page.getByRole("button", { name: "Open Orka", exact: true }),
    ).toBeInViewport();
    await page.screenshot({
      animations: "disabled",
      path: info.outputPath(`invite-${width}.png`),
    });
  });

test("search keeps offscreen selections and a suggested destination requires confirmation", async ({
  page,
}) => {
  await fixture(page, { step: "discover", sample: true, suggestedMatch: true });
  await page.getByRole("button", { name: "Find my projects" }).click();
  await expect(page.getByText("0 of 3 selected")).toBeVisible();
  await page.getByRole("checkbox", { name: /Orka/ }).check();
  const search = page.getByRole("searchbox", { name: "Search projects" });
  await search.fill("~/Developer/nimbus");
  await expect(page.getByRole("checkbox")).toHaveCount(1);
  await page.getByRole("button", { name: "Select visible" }).click();
  await expect(page.getByText("2 of 3 selected")).toBeVisible();
  await page.getByRole("button", { name: "Unselect visible" }).click();
  await search.clear();
  await expect(page.getByRole("checkbox", { name: /Orka/ })).toBeChecked();
  await page.getByRole("button", { name: "Proceed", exact: true }).click();
  const start = page.getByRole("button", {
    name: "Start Syncing",
    exact: true,
  });
  await expect(start).toBeDisabled();
  await expect(page.getByText("~/Developer/orka")).toBeVisible();
  await page.getByRole("combobox", { name: "Connect Orka to project" }).click();
  await page
    .getByRole("option", { name: "Personal Orka · Suggested match" })
    .click();
  await expect(start).toBeEnabled();
  await page.getByRole("button", { name: "Set up later" }).click();
  await page.locator(".workspace-header .sync-status").click();
  const saved = page
    .getByRole("dialog", { name: "Sync status and notifications" })
    .locator(".sync-needs-row");
  await expect(saved).toHaveText(/^Setup savedPick up where you left off/);
  await saved
    .getByRole("button", { name: "Resume Setup saved", exact: true })
    .click();
  await expect(
    page.getByRole("combobox", { name: "Connect Orka to project" }),
  ).toContainText("Personal Orka");
  expect((await calls(page)).some((c) => c.args.action === "batch-sync")).toBe(
    false,
  );
});

test("the sync overlay exposes completion count and continues into the workspace", async ({
  page,
}) => {
  await fixture(page, { step: "syncing", sample: true, partialSync: true });
  const dialog = page.getByRole("dialog", { name: "Syncing your projects" });
  await expect(dialog.getByRole("status")).toContainText(
    "1 of 3 projects synced",
  );
  await dialog.getByRole("button", { name: "Open Orka" }).click();
  await expect(dialog).toHaveCount(0);
  await page.locator(".workspace-header .sync-status").click();
  const panel = page.getByRole("dialog", {
    name: "Sync status and notifications",
  });
  await expect(
    panel.getByRole("region", { name: "Current sync" }),
  ).toBeVisible();
  await expect(panel.locator(".sync-needs-row")).toHaveCount(0);
});

test("local sync exclusions identify the resource and explain recovery", async ({
  page,
}) => {
  await fixture(page, {
    step: "sync-error",
    sample: true,
    localExclusions: true,
  });
  await expect(
    page.getByRole("heading", { name: "Some resources were kept local" }),
  ).toBeVisible();
  await expect(
    page.getByText("design-review ·", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("session.jsonl ·", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText(/replace the link with a regular file/i),
  ).toBeVisible();
  await expect(
    page.getByText(/start a new session for future work/i),
  ).toBeVisible();
  await expect(page.getByRole("button", { name: "Scan again" })).toBeEnabled();
});

test("a changed connection prompts review before sync can resume", async ({
  page,
}, info) => {
  await fixture(page, {
    step: "sync-error",
    projectNames: ["Orka"],
    destinationChanged: true,
  });
  await expect(
    page.getByText("This folder’s connection changed", {
      exact: false,
    }),
  ).toBeVisible();
  await page.screenshot({
    animations: "disabled",
    path: info.outputPath("destination-review.png"),
  });
  await page.getByRole("button", { name: "Review destinations" }).click();
  await expect(page.getByText("Connected to Team Orka")).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Start Syncing" }),
  ).toBeEnabled();
});
