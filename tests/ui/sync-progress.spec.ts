import { test, expect, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import type {
  Snapshot,
  SyncProgress,
  SyncQueueEntry,
} from "../../apps/mac/src/types.js";

declare global {
  interface Window {
    syncProgressFixture: {
      progress: SyncProgress | null;
      queue: SyncQueueEntry[];
      sync: Snapshot["sync"];
      running: boolean;
      errors: Snapshot["errors"];
      resources: Snapshot["resources"];
      bindings: Snapshot["bindings"];
      outbox: Snapshot["outbox"];
      calls: string[];
      cancelled: string[];
      projectNames: Record<string, string>;
      previews: { projectId?: string; resourceId?: string }[];
      keptSkills: { projectId?: string; resourceId?: string; token?: string }[];
      planPreviews: {
        projectId?: string;
        resourceId?: string;
        uploadId?: string;
      }[];
    };
  }
}

test.beforeEach(async ({ page }) => {
  await page.addInitScript(() => {
    const fixture: Window["syncProgressFixture"] = {
      progress: null,
      queue: [],
      sync: { online: true, lastSync: "2026-11-13T08:00:00Z" },
      running: true,
      errors: [],
      resources: [],
      bindings: [],
      outbox: [],
      calls: [],
      cancelled: [],
      projectNames: { one: "Orka", two: "Docs", three: "Site" },
      previews: [],
      keptSkills: [],
      planPreviews: [],
    };
    Object.assign(window, {
      syncProgressFixture: fixture,
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        unregisterCallback: () => {},
        invoke: async (
          name: string,
          args?: {
            projectId?: string;
            action?: string;
            input?: {
              projectId?: string;
              resourceId?: string;
              token?: string;
              uploadId?: string;
            };
          },
        ) => {
          fixture.calls.push(name);
          if (name === "snapshot")
            return {
              user: "user",
              config: { apiUrl: "https://test.local", syncMinutes: 15 },
              projects: [
                {
                  id: "one",
                  name: fixture.projectNames.one,
                  path: "/test/orka",
                  role: "owner",
                },
                {
                  id: "two",
                  name: fixture.projectNames.two,
                  path: "/test/docs",
                  role: "owner",
                  governed: true,
                },
                {
                  id: "three",
                  name: fixture.projectNames.three,
                  path: "/test/site",
                  role: "owner",
                },
              ],
              resources: fixture.resources,
              bindings: fixture.bindings,
              conflicts: [],
              activity: [],
              outbox: fixture.outbox,
              errors: fixture.errors,
              sync: fixture.sync,
              syncProgress: fixture.progress,
              daemon: { running: fixture.running },
              devices: [],
              deviceId: "device",
              background: true,
            } satisfies Snapshot;
          if (name === "sync_progress")
            return { user: "user", progress: fixture.progress };
          if (name === "sync_queue_state") return fixture.queue;
          if (name === "inspect_resource")
            return {
              content: "# Writing guide\n\nUse the shared examples.\n",
              previous: null,
              paths: [],
            };
          if (
            name === "resource_command" &&
            args?.action === "preview-upload"
          ) {
            const { projectId, resourceId, uploadId } = args.input ?? {};
            fixture.planPreviews.push({ projectId, resourceId, uploadId });
            return {
              previewToken: "plan-review-token",
              title: "Release plan",
              revision: 2,
              before: { "content.md": "Shared milestone" },
              files: { "content.md": "Queued milestone" },
              beforeManifest: [
                { path: "content.md", hash: "current", binary: false },
              ],
              afterManifest: [
                { path: "content.md", hash: "queued", binary: false },
              ],
              note: "Review the latest shared plan and queued snapshot.",
            };
          }
          if (
            name === "governance_command" &&
            args?.action === "preview-install"
          ) {
            fixture.previews.push(args.input ?? {});
            return {
              token: "review-token",
              revision: 2,
              dirty: true,
              before: {
                "SKILL.md": "# Writing guide\n\nUse the local examples.\n",
              },
              after: {
                "SKILL.md": "# Writing guide\n\nUse the shared examples.\n",
              },
              copies: [
                {
                  path: "/test/docs/.agents/skills/skill-0",
                  files: {
                    "SKILL.md": "# Writing guide\n\nUse the shared examples.\n",
                  },
                },
                {
                  path: "/test/docs/.claude/skills/skill-0",
                  files: {
                    "SKILL.md": "# Writing guide\n\nUse the local examples.\n",
                  },
                },
              ],
            };
          }
          if (
            name === "governance_command" &&
            args?.action === "keep-skill-copies"
          ) {
            fixture.keptSkills.push(args.input ?? {});
            const { resourceId, projectId } = args.input ?? {};
            fixture.errors = fixture.errors.filter(
              ({ source }) =>
                !source.startsWith(`${projectId}:`) ||
                !source.endsWith(`:scan:skills/${resourceId}`),
            );
            fixture.bindings = fixture.bindings.map((binding) =>
              binding.resourceId === resourceId &&
              binding.projectId === projectId
                ? {
                    ...binding,
                    installationState: "kept_local",
                    skillReviewFingerprint: null,
                  }
                : binding,
            );
            return {};
          }
          if (name === "cancel_sync") {
            fixture.cancelled.push(args?.projectId ?? "");
            fixture.queue = fixture.queue.flatMap((entry) => {
              if (entry.projectId !== args?.projectId) return [entry];
              return entry.state === "running"
                ? [{ ...entry, cancelRequested: true }]
                : [];
            });
            return;
          }
          if (name === "background_agent") {
            fixture.running = true;
            return null;
          }
          if (name === "sync_now") {
            fixture.progress = { label: "Waiting for sync to start…" };
            return;
          }
          return {};
        },
      },
    });
  });
  await page.goto("/");
  await expect(page.locator(".workspace-header .sync-status")).toBeVisible();
});

async function setProgress(page: Page, progress: SyncProgress | null) {
  await page.evaluate((value) => {
    window.syncProgressFixture.progress = value;
  }, progress);
}

const chip = (page: Page) => page.locator(".workspace-header .sync-status");

async function openSync(page: Page) {
  await chip(page).click();
  const dialog = page.getByRole("dialog", {
    name: "Sync status and notifications",
  });
  await expect(dialog).toBeVisible();
  return dialog;
}

const nowBlock = (page: Page) =>
  page.getByRole("region", { name: "Current sync" });

test("Sync now confirms in place without a toast or an estimated bar", async ({
  page,
}) => {
  const dialog = await openSync(page);
  await dialog.getByRole("button", { name: "Sync now", exact: true }).click();
  await expect(nowBlock(page)).toContainText("Waiting for sync to start…");
  await expect(dialog.getByRole("progressbar")).toHaveCount(0);
  await expect(dialog.locator(".sync-ring")).toBeVisible();
  await expect(page.getByText("Sync requested")).toHaveCount(0);
  await setProgress(page, {
    label: "Checking local files",
    detail: "Orka · .agents/skills/writing/SKILL.md",
    completed: 0,
    total: null,
  });
  await expect(nowBlock(page)).toContainText(".agents/skills/writing/SKILL.md");
  await expect(nowBlock(page)).not.toContainText("%");
  await expect(dialog.getByRole("progressbar")).toHaveCount(0);
  await expect(chip(page)).toHaveText("Syncing");
  expect(await page.evaluate(() => window.syncProgressFixture.calls)).toContain(
    "sync_now",
  );
});

test("known batches show the count, item and progress line and survive closing", async ({
  page,
}) => {
  await setProgress(page, {
    projectId: "one",
    label: "Uploading changes",
    detail: "Orka · AGENTS.md",
    completed: 2,
    total: 8,
    direction: "upload",
  });
  const dialog = await openSync(page);
  const bar = dialog.getByRole("progressbar", { name: "Uploading changes" });
  await expect(bar).toHaveAttribute("aria-valuenow", "2");
  await expect(bar).toHaveAttribute("aria-valuemax", "8");
  await expect(bar).toHaveAttribute("aria-valuetext", "2 of 8 complete");
  await expect(nowBlock(page)).toContainText(
    "Orka · 2 of 8 changes · AGENTS.md",
  );
  await page.keyboard.press("Escape");
  await expect(chip(page)).toBeFocused();
  await setProgress(page, {
    projectId: "one",
    label: "Uploading changes",
    detail: "Orka · CLAUDE.md",
    completed: 5,
    total: 8,
    direction: "upload",
  });
  await openSync(page);
  await expect(bar).toHaveAttribute("aria-valuenow", "5");
  await expect(nowBlock(page)).toContainText("5 of 8 changes · CLAUDE.md");
  await setProgress(page, {
    projectId: "one",
    label: "Downloading updates",
    detail: "Orka · 30 updates received",
    completed: 30,
    total: null,
    direction: "download",
  });
  await expect(dialog.getByRole("progressbar")).toHaveCount(0);
  await expect(nowBlock(page)).toContainText("Downloading updates");
  await expect(nowBlock(page)).toContainText("30 updates received");
});

test("unknown and empty totals spin a ring and never draw a line", async ({
  page,
}) => {
  const dialog = await openSync(page);
  for (const total of [undefined, null, 0]) {
    await setProgress(page, { label: "Preparing sync", completed: 0, total });
    await expect(nowBlock(page)).toContainText("Preparing sync");
    await expect(dialog.locator(".sync-ring")).toBeVisible();
    await expect(dialog.getByRole("progressbar")).toHaveCount(0);
  }
});

test("completion returns to Up to date and offline has no action", async ({
  page,
}) => {
  const dialog = await openSync(page);
  const sync = dialog.getByRole("button", { name: "Sync now", exact: true });
  await sync.click();
  await expect(nowBlock(page)).toContainText("Waiting for sync to start…");
  await setProgress(page, null);
  await expect(nowBlock(page)).toContainText("Up to date");
  await expect(nowBlock(page)).toContainText("· 3 projects");
  await expect(sync).toBeEnabled();
  await expect(chip(page)).toHaveText("Up to date");
  await sync.click();
  await expect(nowBlock(page)).toContainText("Waiting for sync to start…");
  await page.evaluate(() => {
    window.syncProgressFixture.progress = null;
    window.syncProgressFixture.sync = {
      online: false,
      lastSync: "2026-11-13T08:00:00Z",
      error: "Cloud unavailable; local work stays queued",
      reason: "offline",
    };
  });
  await expect(nowBlock(page)).toContainText("Offline");
  await expect(nowBlock(page)).toContainText(
    "Changes sync when you’re back online",
  );
  await expect(nowBlock(page).getByRole("button")).toHaveCount(0);
  await expect(chip(page)).toHaveText("Offline");
});

test("offline keeps queued work in Up next with Offline pills", async ({
  page,
}) => {
  await queueThreeProjects(page);
  await page.evaluate(() => {
    window.syncProgressFixture.sync = {
      online: false,
      lastSync: "2026-11-13T08:00:00Z",
      error: "Cloud unavailable; local work stays queued",
      reason: "offline",
    };
  });
  await expect(chip(page)).toHaveText("Offline");
  const dialog = await openSync(page);
  const rows = dialog.locator(".sync-next-row");
  await expect(rows).toHaveCount(3);
  await expect(rows.locator(".sync-pill")).toHaveText([
    "Offline",
    "Offline",
    "Offline",
  ]);
});

test("a service failure reads Can’t connect and Retry asks for a sync", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(() => {
    const fixture = window.syncProgressFixture;
    fixture.sync = {
      online: false,
      lastSync: "2026-11-13T08:00:00Z",
      error:
        "Sync authentication: Cannot read Thencee's Keychain session: access denied",
      reason: "service",
    };
    fixture.queue = [
      {
        projectId: "three",
        state: "waiting",
        reason: "timer",
        attempts: 1,
        notBefore: new Date(Date.now() + 60_000).toISOString(),
      },
    ];
  });
  await expect(chip(page)).toHaveText("Can’t connect");
  const dialog = await openSync(page);
  await expect(nowBlock(page)).toContainText("Can’t connect");
  await expect(nowBlock(page)).toContainText("Next try in 1 min");
  const detail = nowBlock(page).getByText(
    /Cannot read Thencee's Keychain session/,
  );
  await expect(detail).toBeInViewport({ ratio: 1 });
  expect(
    await detail.evaluate(
      (el) =>
        el.scrollWidth <= el.clientWidth && el.scrollHeight <= el.clientHeight,
    ),
  ).toBe(true);
  await expect(
    dialog.locator(".sync-next-row").filter({ hasText: "Site" }),
  ).toContainText("Retry in 1 min");
  await nowBlock(page).getByRole("button", { name: "Retry" }).click();
  await expect
    .poll(() => page.evaluate(() => window.syncProgressFixture.calls))
    .toContain("sync_now");
});

test("sync off offers Turn on, which starts background sync in place", async ({
  page,
}) => {
  await queueThreeProjects(page);
  await page.evaluate(() => {
    window.syncProgressFixture.running = false;
  });
  await expect(chip(page)).toHaveText("Sync off");
  const dialog = await openSync(page);
  await expect(nowBlock(page)).toContainText("Sync is off");
  await expect(nowBlock(page)).toContainText("Background sync is off");
  await expect(dialog.getByRole("progressbar")).toHaveCount(0);
  await expect(dialog.getByRole("tablist")).toHaveCount(0);
  await expect(dialog.locator(".sync-next-row")).toHaveCount(0);
  await nowBlock(page).getByRole("button", { name: "Turn on" }).click();
  await expect
    .poll(() => page.evaluate(() => window.syncProgressFixture.calls))
    .toEqual(expect.arrayContaining(["background_agent", "sync_now"]));
  await expect(dialog).toBeVisible();
  await expect(nowBlock(page)).not.toContainText("Sync is off");
  await expect(chip(page)).not.toHaveText("Sync off");
});

test("signed out offers only Sign in", async ({ page }) => {
  await queueThreeProjects(page);
  await page.evaluate(() => {
    window.syncProgressFixture.progress = null;
    window.syncProgressFixture.sync = {
      online: false,
      error: "Sign in required",
      reason: "signedOut",
    };
  });
  await expect(chip(page)).toHaveText("Signed out");
  const dialog = await openSync(page);
  await expect(nowBlock(page)).toContainText("Sign in to sync your projects");
  await expect(dialog.getByRole("tablist")).toHaveCount(0);
  await expect(dialog.getByRole("tabpanel")).toHaveCount(0);
  await nowBlock(page).getByRole("button", { name: "Sign in" }).click();
  await expect(dialog).toHaveCount(0);
  await expect
    .poll(() => page.evaluate(() => window.syncProgressFixture.calls))
    .toContain("sign_out");
});

test("quiet states each read once in the Now block and the chip", async ({
  page,
}) => {
  const states = [
    {
      sync: null,
      outbox: [],
      heading: "Connecting…",
      chip: "Connecting",
      action: null,
    },
    {
      sync: { online: true },
      outbox: [],
      heading: "Not synced yet",
      chip: "Connected",
      action: "Sync now",
    },
    {
      sync: { online: true, lastSync: "2026-11-13T08:00:00Z" },
      outbox: [{ id: "up", project: "one", resourceId: "notes", error: null }],
      heading: "1 change waiting",
      chip: "Pending",
      action: "Sync now",
    },
  ];
  const dialog = await openSync(page);
  for (const state of states) {
    await page.evaluate(({ sync, outbox }) => {
      window.syncProgressFixture.sync = sync;
      window.syncProgressFixture.outbox = outbox;
    }, state);
    await expect(nowBlock(page)).toContainText(state.heading);
    await expect(chip(page)).toHaveText(state.chip);
    await expect(nowBlock(page).getByRole("button")).toHaveText(
      state.action ? [state.action] : [],
    );
    await expect(dialog.getByRole("tablist")).toHaveCount(0);
  }
  await expect(chip(page)).toHaveAttribute("aria-label", "Changes pending");
});

async function queueThreeProjects(page: Page) {
  await page.evaluate(() => {
    window.syncProgressFixture.queue = [
      {
        projectId: "one",
        state: "running",
        reason: "sync now",
        attempts: 0,
        notBefore: null,
      },
      {
        projectId: "two",
        state: "queued",
        reason: "local",
        attempts: 0,
        notBefore: null,
      },
      {
        projectId: "three",
        state: "waiting",
        reason: "timer",
        attempts: 2,
        notBefore: new Date(Date.now() + 120_000).toISOString(),
      },
    ];
    window.syncProgressFixture.progress = {
      projectId: "one",
      label: "Uploading changes",
      detail: "Orka · AGENTS.md",
      completed: 2,
      total: 8,
      direction: "upload",
    };
  });
}

async function seedSyncReviews(page: Page) {
  await page.evaluate(() => {
    const fixture = window.syncProgressFixture;
    const titles = ["Writing guide", "Release checklist", "Review workflow"];
    fixture.resources = titles.map((title, index) => ({
      resourceId: `skill-${index}`,
      projectId: "two",
      ...(index === 0 ? { sourceId: "source-two" } : {}),
      kind: "skill",
      logicalPath: `skill-${index}`,
      source: "shared",
      title,
      files: [
        { path: "SKILL.md", hash: "shared", size: 12, executable: false },
      ],
      deleted: false,
      owner: "user",
      updatedBy: "user",
      updatedAt: "2026-11-13T08:00:00Z",
      hash: "shared",
      revision: 2,
    }));
    fixture.bindings = fixture.resources.map((resource, index) => {
      const { resourceId, projectId, revision } = resource;
      return {
        resourceId,
        projectId,
        paths: [
          `/test/docs/.agents/skills/${resourceId}`,
          `/test/docs/.claude/skills/${resourceId}`,
        ],
        installationState: "locally_modified",
        availableRevision: revision,
        ...(index === 0
          ? { base: resource, skillReviewFingerprint: "same-revision-conflict" }
          : {}),
      };
    });
    fixture.errors = fixture.resources.map(
      ({ resourceId, projectId, sourceId }) => ({
        source: `${projectId}:${sourceId ? `${sourceId}:` : ""}scan:skills/${resourceId}`,
        error:
          "Local skill edits preserved; resolve them before applying the shared update",
      }),
    );
    fixture.queue = [
      {
        projectId: "three",
        state: "waiting",
        reason: "timer",
        attempts: 2,
        notBefore: new Date(Date.now() + 120_000).toISOString(),
      },
    ];
  });
}

test("skill reviews from another project open first and leave retries in Up next", async ({
  page,
}) => {
  await seedSyncReviews(page);
  await expect(chip(page)).toHaveAttribute(
    "aria-label",
    "Waiting to retry, 3 items need you",
  );
  const dialog = await openSync(page);
  await expect(nowBlock(page)).toContainText("Waiting to retry");
  await expect(nowBlock(page)).toContainText("Retry in 2 min");
  const needsYou = dialog.getByRole("tab", { name: /Needs you/ });
  await expect(needsYou).toHaveAttribute("aria-selected", "true");
  await expect(needsYou).toHaveText("Needs you3");
  const rows = dialog.locator(".sync-needs-row");
  await expect(rows).toHaveCount(3);
  await expect(
    dialog.getByRole("button", { name: "Docs 3 notifications" }),
  ).toHaveAttribute("aria-expanded", "true");
  await expect(rows.first()).toContainText("Local copies need review");
  const action = dialog.getByRole("button", { name: "Review Writing guide" });
  await expect(action).toBeEnabled();
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);
  await dialog.getByRole("tab", { name: /Up next/ }).click();
  const retry = dialog.locator(".sync-next-row");
  await expect(retry).toHaveCount(1);
  await expect(retry).toContainText("Site");
  await expect(retry).toContainText("Retry in 2 min");

  await page.evaluate(() => {
    window.syncProgressFixture.queue = [];
  });
  await expect(retry).toHaveCount(0);
  await expect(dialog.getByRole("tabpanel")).toHaveText("Nothing queued");
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 3 items");
  await expect(chip(page)).toHaveText("Needs you3");
  await needsYou.click();
  await action.focus();
  await action.press("Enter");
  await expect(dialog).toHaveCount(0);
  const preview = page.getByRole("dialog", { name: "Review local update" });
  await expect(preview).toBeVisible();
  const copies = preview.getByRole("region", { name: "Affected copies" });
  await expect(copies).toContainText("Copies don’t match · 2 copies");
  await expect(copies.getByRole("listitem")).toHaveText([
    ".agents/skills/skill-0",
    ".claude/skills/skill-0",
  ]);
  await expect
    .poll(() => page.evaluate(() => window.syncProgressFixture.previews))
    .toEqual([{ projectId: "two", resourceId: "skill-0" }]);
  await preview.getByRole("button", { name: "Keep local copies" }).click();
  await expect(preview).toHaveCount(0);
  expect(
    await page.evaluate(() => window.syncProgressFixture.keptSkills),
  ).toEqual([
    { projectId: "two", resourceId: "skill-0", token: "review-token" },
  ]);
  await openSync(page);
  await expect(action).toHaveCount(0);
  await expect(rows).toHaveCount(2);
});

test("a stale plan opens its exact shared-versus-queued review from its row", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.evaluate(() => {
    const fixture = window.syncProgressFixture;
    fixture.resources = [
      {
        resourceId: "plan-0",
        projectId: "two",
        kind: "plan",
        logicalPath: "codex/plans/release.md",
        source: "codex",
        title: "Release plan",
        files: [
          { path: "content.md", hash: "shared", size: 12, executable: false },
        ],
        deleted: false,
        owner: "user",
        updatedBy: "user",
        updatedAt: "2026-11-13T08:00:00Z",
        hash: "shared",
        revision: 2,
      },
    ];
    fixture.outbox = [
      {
        id: "upload-0",
        project: "two",
        resourceId: "plan-0",
        kind: "plan",
        title: "Release plan",
        error:
          "409: Resource changed; refresh and review the exact version again",
        reviewable: true,
      },
    ];
  });
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 1 item");
  const dialog = await openSync(page);
  const row = dialog.locator(".sync-needs-row");
  await expect(row).toHaveCount(1);
  await expect(row).toContainText("Release plan");
  await expect(row).toContainText("Shared version changed since you queued it");
  await expect(dialog.getByRole("button", { name: /^Retry/ })).toHaveCount(0);
  await row.getByRole("button", { name: "Review Release plan" }).click();
  await expect(dialog).toHaveCount(0);
  const preview = page.getByRole("dialog", { name: "Review queued upload" });
  await expect(preview).toContainText("Shared milestone");
  await expect(preview).toContainText("Queued milestone");
  await expect(
    preview.getByRole("button", { name: "Queue reviewed update" }),
  ).toBeInViewport();
  expect(
    await page.evaluate(() => window.syncProgressFixture.planPreviews),
  ).toEqual([{ projectId: "two", resourceId: "plan-0", uploadId: "upload-0" }]);
});

test("Up next lists the rest of the queue with exact retry times and Cancel", async ({
  page,
  browserName,
}) => {
  await queueThreeProjects(page);
  const dialog = await openSync(page);
  await expect(dialog.getByText("All projects", { exact: true })).toHaveCount(
    0,
  );
  await expect(nowBlock(page)).toContainText("Uploading changes");
  await expect(nowBlock(page)).toContainText(
    "Orka · 2 of 8 changes · AGENTS.md",
  );
  await expect(dialog.getByRole("tab", { name: /Up next/ })).toHaveAttribute(
    "aria-selected",
    "true",
  );
  const row = (name: string) =>
    dialog.locator(".sync-next-row").filter({ hasText: name });
  await expect(dialog.locator(".sync-next-row")).toHaveCount(2);
  await expect(row("Orka")).toHaveCount(0);
  await expect(row("Docs").locator(".sync-pill")).toHaveText("Queued");
  await expect(row("Site").locator(".sync-pill")).toHaveText("Retry in 2 min");
  await expect(row("Site").locator(".sync-pill")).toHaveAttribute(
    "data-tone",
    "amber",
  );
  const exactRetryTime = await page.evaluate(() =>
    new Date(window.syncProgressFixture.queue[2].notBefore!).toLocaleString(),
  );
  await expect(row("Site").locator(".sync-pill")).toHaveAttribute(
    "title",
    `Retry scheduled for ${exactRetryTime}`,
  );
  for (const name of ["Docs", "Site"]) {
    await expect(
      row(name).getByRole("button", { name: `Cancel sync for ${name}` }),
    ).toBeEnabled();
  }
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);
  await dialog.getByRole("tabpanel").focus();
  await page.keyboard.press(browserName === "webkit" ? "Alt+Tab" : "Tab");
  const docsCancel = row("Docs").getByRole("button", {
    name: "Cancel sync for Docs",
  });
  await expect(docsCancel).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(row("Docs")).toHaveCount(0);
  const siteCancel = row("Site").getByRole("button", {
    name: "Cancel sync for Site",
  });
  await expect(siteCancel).toBeFocused();
  await siteCancel.press("Enter");
  await expect(row("Site")).toHaveCount(0);
  await expect(dialog.getByRole("tablist")).toHaveCount(0);
  await expect(
    nowBlock(page).getByRole("button", { name: "Stop sync for Orka" }),
  ).toBeFocused();
  expect(
    await page.evaluate(() => window.syncProgressFixture.cancelled),
  ).toEqual(["two", "three"]);
});

test("Stop holds Stopping… until the worker settles and the next project starts", async ({
  page,
}) => {
  await queueThreeProjects(page);
  const dialog = await openSync(page);
  const stop = nowBlock(page).getByRole("button", {
    name: "Stop sync for Orka",
  });
  await stop.click();
  await expect(nowBlock(page)).toContainText("Stopping…");
  await expect(nowBlock(page)).toContainText("Finishing AGENTS.md");
  await expect(stop).toBeDisabled();
  await expect(dialog.getByRole("progressbar")).toHaveCount(0);
  await expect(chip(page)).toHaveText("Stopping…");
  await expect(page.getByText("Sync cancelled", { exact: true })).toHaveCount(
    0,
  );
  expect(
    await page.evaluate(() => window.syncProgressFixture.cancelled),
  ).toEqual(["one"]);
  await page.evaluate(() => {
    window.syncProgressFixture.queue = window.syncProgressFixture.queue
      .filter((entry) => entry.projectId !== "one")
      .map((entry) =>
        entry.projectId === "two" ? { ...entry, state: "running" } : entry,
      );
    window.syncProgressFixture.progress = {
      projectId: "two",
      label: "Downloading updates",
      detail: "Docs · README.md",
      completed: 1,
      total: 3,
      direction: "download",
    };
  });
  await expect(nowBlock(page)).toContainText("Downloading updates");
  await expect(nowBlock(page)).toContainText("1 of 3 updates · README.md");
  await expect(
    nowBlock(page).getByRole("button", { name: "Stop sync for Docs" }),
  ).toBeEnabled();
  await expect(dialog.locator(".sync-next-row")).toHaveText([
    /^Site.*Retry in 2 min/,
  ]);
  await page.keyboard.press("Escape");
  await expect(chip(page)).toBeFocused();
});

test("a stale project's progress cannot show under a different active project", async ({
  page,
}) => {
  await queueThreeProjects(page);
  await setProgress(page, {
    projectId: "two",
    label: "Downloading updates",
    detail: "Docs-only stale file",
    completed: 4,
    total: 5,
  });
  const dialog = await openSync(page);
  await expect(nowBlock(page)).toContainText("Preparing sync");
  await expect(nowBlock(page)).toContainText("Orka");
  await expect(dialog).not.toContainText("Docs-only stale file");
  await expect(dialog.getByRole("progressbar")).toHaveCount(0);
});

for (const size of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`the Now block and switcher stay put above scrolling issues at ${size.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await page.emulateMedia({ reducedMotion: "reduce" });
    const detail = `Orka · ${"WWWWWWWWWWWW/".repeat(60)}AGENTS.md`;
    await page.evaluate(() => {
      window.syncProgressFixture.errors = Array.from(
        { length: 24 },
        (_, i) => ({
          source: `one:file-${i}`,
          error: `File ${i} needs review before syncing`,
        }),
      );
    });
    await queueThreeProjects(page);
    await setProgress(page, {
      projectId: "one",
      label: "Applying updates on this Mac",
      detail,
      completed: 3,
      total: 12,
      direction: "download",
    });
    await expect(chip(page)).toHaveAttribute(
      "aria-label",
      "Syncing, 24 items need you",
    );
    const dialog = await openSync(page);
    await dialog.getByRole("button", { name: "Orka 24 notifications" }).click();
    const firstIssue = dialog.getByText("File 0 needs review before syncing", {
      exact: true,
    });
    await expect(firstIssue).toBeVisible();
    await expect(nowBlock(page).locator("p")).toHaveAttribute(
      "title",
      `Orka · 3 of 12 updates · ${detail.slice("Orka · ".length)}`,
    );
    const list = dialog.getByRole("tabpanel");
    const bounds = (await dialog.boundingBox())!;
    const nowBounds = (await nowBlock(page).boundingBox())!;
    const tabBounds = (await dialog.getByRole("tablist").boundingBox())!;
    const listBounds = (await list.boundingBox())!;
    expect(nowBounds.y + nowBounds.height).toBeLessThanOrEqual(tabBounds.y);
    expect(tabBounds.y + tabBounds.height).toBeLessThanOrEqual(
      listBounds.y + 1,
    );
    expect(bounds.y + bounds.height).toBeLessThanOrEqual(size.height - 11);
    expect(
      await list.evaluate(
        (element) => element.scrollHeight > element.clientHeight,
      ),
    ).toBe(true);
    await expect(list).toHaveAttribute("data-fade", "true");
    await expect(firstIssue).toBeInViewport({ ratio: 1 });
    const lastIssue = dialog.getByText("File 23 needs review before syncing", {
      exact: true,
    });
    await lastIssue.scrollIntoViewIfNeeded();
    await expect(lastIssue).toBeInViewport({ ratio: 1 });
    await expect(list).not.toHaveAttribute("data-fade");
    await expect(dialog.getByRole("progressbar")).toBeInViewport({ ratio: 1 });
    const afterScroll = (await nowBlock(page).boundingBox())!;
    expect(afterScroll.y).toBeCloseTo(nowBounds.y, 0);
    expect(afterScroll.height).toBeCloseTo(nowBounds.height, 0);
    expect(
      await dialog
        .locator(".sync-now-track > span")
        .evaluate((bar) => getComputedStyle(bar).transitionDuration),
    ).toBe("0s");
    const accessibility = await new AxeBuilder({ page })
      .include(".sync-menu")
      .analyze();
    expect(accessibility.violations).toEqual([]);
  });
}

test("an overflowing list fades as soon as it expands", async ({ page }) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(() => {
    window.syncProgressFixture.errors = Array.from({ length: 24 }, (_, i) => ({
      source: `one:file-${i}`,
      error: `File ${i} needs review before syncing`,
    }));
  });
  await expect(chip(page)).toHaveAttribute("aria-label", /24 items/);
  await page.evaluate(() => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (name: string, args?: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = (name, args) =>
      name === "snapshot" ? new Promise(() => {}) : invoke(name, args);
  });
  const dialog = await openSync(page);
  const list = dialog.getByRole("tabpanel");
  await expect(list).not.toHaveAttribute("data-fade");
  await dialog.getByRole("button", { name: "Orka 24 notifications" }).click();
  await expect(list).toHaveAttribute("data-fade", "true");
  await list.evaluate((element) => element.scrollTo(0, element.scrollHeight));
  await expect(list).not.toHaveAttribute("data-fade");
});

for (const size of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`long project names truncate and pills stay on one line at ${size.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await page.evaluate(() => {
      window.syncProgressFixture.projectNames.one = "Website";
      window.syncProgressFixture.projectNames.two =
        "Documentation and onboarding guidance across every repository";
      window.syncProgressFixture.projectNames.three =
        "Orka desktop with a very long project name and connected repositories";
    });
    await queueThreeProjects(page);
    const dialog = await openSync(page);
    const rows = dialog.locator(".sync-next-row");
    await expect(rows).toHaveCount(2);
    await expect(rows.first()).toContainText(
      "Documentation and onboarding guidance across every repository",
    );
    const layout = await rows.evaluateAll((elements) =>
      elements.map((element) => {
        const name = element.querySelector(".sync-next-name")!;
        const pill = element.querySelector(".sync-pill")!;
        const style = getComputedStyle(pill);
        const text =
          pill.getBoundingClientRect().height -
          parseFloat(style.paddingTop) -
          parseFloat(style.paddingBottom);
        return {
          fits: element.scrollWidth <= element.clientWidth + 1,
          truncated: name.scrollWidth > name.clientWidth,
          pillLines: Math.round(text / parseFloat(style.lineHeight)),
        };
      }),
    );
    for (const row of layout) {
      expect(row).toEqual({ fits: true, truncated: true, pillLines: 1 });
    }
    await rows.first().hover();
    const cancel = rows
      .first()
      .getByRole("button", { name: /^Cancel sync for Documentation/ });
    await expect(cancel).toBeVisible();
    const hit = (await cancel.boundingBox())!;
    expect(hit.width).toBe(24);
    expect(hit.height).toBe(24);
    const bounds = (await dialog.boundingBox())!;
    expect(bounds.x).toBeGreaterThanOrEqual(11);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(size.width - 11);
    const accessibility = await new AxeBuilder({ page })
      .include(".sync-menu")
      .analyze();
    expect(accessibility.violations).toEqual([]);
  });
}
