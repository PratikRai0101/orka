import { test, expect, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";

const chip = (page: Page) => page.locator(".workspace-header .sync-status");
const panel = (page: Page) =>
  page.getByRole("dialog", { name: "Sync status and notifications" });
const reviews = (page: Page) =>
  page.getByRole("region", { name: "Reviews", exact: true });
const viewButton = (page: Page, name: "Open" | "History") =>
  reviews(page)
    .getByRole("group", { name: "Reviews view", exact: true })
    .getByRole("button", { name, exact: true });

async function openPanel(page: Page) {
  await chip(page).click();
  await expect(panel(page)).toBeVisible();
  return panel(page);
}

async function addTeamRequest(page: Page) {
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    const [pending] = fixture.state.reviewRequests!;
    fixture.state = {
      ...fixture.state,
      reviewRequests: [
        ...fixture.state.reviewRequests!,
        {
          ...pending,
          id: "team",
          title: "Team notes",
          author: "teammate",
          resourceId: "notes",
        },
      ],
    };
  });
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 5 items");
}

test.beforeEach(async ({ page }) => {
  await syncAttentionFixture(page);
  await page.goto("/");
});

test("a privately retained skill leaves sync and Reviews quiet", async ({
  page,
}) => {
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 4 items");
  await page.evaluate(() => {
    const f = window.attentionFixture;
    const skill = f.state.resources.find((r) => r.kind === "skill")!;
    f.state = {
      ...f.state,
      bindings: [
        {
          projectId: skill.projectId,
          resourceId: skill.resourceId,
          installationState: "retained",
          skillReviewFingerprint: "retained-revision",
        },
      ],
      drafts: [
        {
          id: "retained-skill",
          projectId: skill.projectId,
          resource: skill,
          status: "retained",
          createdAt: "2026-12-01T00:00:00Z",
        },
      ],
      outbox: [],
      errors: [],
      conflicts: [],
      reviewRequests: [],
    };
  });
  await expect(chip(page)).not.toHaveAccessibleName(/Needs you/);
  await page.getByRole("button", { name: "Reviews", exact: true }).click();
  await expect(reviews(page).getByText("Nothing to review")).toBeVisible();
});

test("Needs you covers every project with one row per resource and one action each", async ({
  page,
}) => {
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 4 items");
  await expect(chip(page)).toHaveText("Needs you4");
  const dialog = await openPanel(page);
  const needsYou = dialog.getByRole("tab", { name: /Needs you/ });
  await expect(needsYou).toHaveAttribute("aria-selected", "true");
  await expect(needsYou).toHaveText("Needs you4");
  await expect(
    dialog.getByRole("button", { name: "Product 3 notifications" }),
  ).toHaveAttribute("aria-expanded", "true");
  await expect(
    dialog.getByRole("button", { name: "Docs 1 notification" }),
  ).toHaveAttribute("aria-expanded", "true");
  const product = dialog.getByRole("list", { name: "Product" });
  await expect(product.locator(".sync-needs-copy strong")).toHaveText([
    "Writing guide",
    "Implementation session",
    "Release checklist",
  ]);
  await expect(product.getByRole("listitem").nth(0)).toContainText(
    "Local copies need review",
  );
  await expect(product.getByRole("listitem").nth(1)).toContainText(
    "Edited here and in the team copy",
  );
  await expect(product.getByRole("listitem").nth(2)).toContainText(
    "Rejected by server · 409: Resource changed",
  );
  const docs = dialog.getByRole("list", { name: "Docs" });
  await expect(docs.getByRole("listitem")).toHaveCount(1);
  await expect(docs).toContainText(
    "Rejected by server · 403: Docs access changed",
  );
  await expect(
    dialog
      .locator(".sync-needs-row")
      .evaluateAll((rows) =>
        rows.map((row) => row.querySelectorAll("button").length),
      ),
  ).resolves.toEqual([1, 1, 1, 1]);
  await expect(
    dialog.getByRole("button", { name: "Resolve Implementation session" }),
  ).toBeVisible();
  await expect(dialog.getByRole("button", { name: /^Retry/ })).toHaveCount(0);
  await expect(dialog).not.toContainText("History");
  await expect(dialog).not.toContainText("All projects");
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);
  await dialog.getByRole("tab", { name: /Up next/ }).click();
  const waiting = dialog.locator(".sync-next-row");
  await expect(waiting).toHaveCount(1);
  await expect(waiting).toContainText("Proposed team guide");
  await expect(waiting.locator(".sync-pill")).toHaveText("Waiting on team");
  await page.keyboard.press("Escape");
  await page.getByRole("combobox", { name: /Select project/ }).click();
  await page.getByRole("option", { name: "Docs", exact: true }).click();
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 4 items");
});

test("a held Only me skill says why in its Up next row", async ({ page }) => {
  await page.evaluate(() => {
    const f = window.attentionFixture;
    f.state = {
      ...f.state,
      errors: [],
      conflicts: [],
      drafts: [],
      outbox: [],
      reviewRequests: [],
      onlyMeHeld: [
        {
          projectId: "one",
          id: "deploy-id",
          title: "deploy",
          installed: false,
        },
      ],
    };
  });
  const dialog = await openPanel(page);
  await dialog.getByRole("tab", { name: /Up next/ }).click();
  const held = dialog.locator(".sync-next-row").filter({ hasText: "deploy" });
  await expect(
    held.getByText(
      "This Only me skill has scripts, so Thencee doesn’t install it on this Mac.",
    ),
  ).toBeVisible();
  await expect(held.locator(".sync-pill")).toHaveText("Not installed");
  await expect(held.locator("[title]:not(.sync-next-name)")).toHaveCount(0);
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);
});

test("a project with a missing folder opens all five prioritized notifications together", async ({
  page,
  browserName,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    fixture.state = {
      ...fixture.state,
      projects: fixture.state.projects.map((project) =>
        project.id === "two"
          ? {
              ...project,
              folderState: "reconnect",
              path: "/synthetic/workspaces/repositories/docs/very-long-folder-name",
            }
          : project,
      ),
      errors: [
        ...fixture.state.errors,
        ...["onboarding.md", "setup.md", "checklist.md"].map((name) => ({
          source: `two:scan:/synthetic/docs/${name}`,
          error: `${name} needs review`,
        })),
      ],
    };
  });
  await expect(chip(page)).toHaveAccessibleName("Needs you, 8 items");
  const dialog = await openPanel(page);
  const needsYou = dialog.getByRole("tab", { name: /Needs you/ });
  const upNext = dialog.getByRole("tab", { name: /Up next/ });
  const projectHeaders = dialog.locator(".sync-needs-project");
  const docsToggle = dialog.getByRole("button", {
    name: /^Docs(?: Missing folder)? 5 notifications$/,
  });
  const productToggle = dialog.getByRole("button", {
    name: "Product 3 notifications",
  });
  const docs = dialog.getByRole("list", { name: "Docs", exact: true });
  const product = dialog.getByRole("list", { name: "Product", exact: true });
  await expect(projectHeaders).toHaveCount(2);
  await expect(projectHeaders.first()).toHaveAccessibleName(
    "Docs Missing folder 5 notifications",
  );
  await expect(docsToggle).toHaveAttribute("aria-expanded", "false");
  await expect(productToggle).toHaveAttribute("aria-expanded", "true");
  await expect(docs).toHaveCount(0);
  await expect(product.getByRole("listitem")).toHaveCount(3);
  await expect(needsYou).toHaveText("Needs you8");

  await docsToggle.press("Space");
  await expect(docsToggle).toBeFocused();
  await expect(docsToggle).toHaveAttribute("aria-expanded", "true");
  await expect(projectHeaders).toHaveCount(2);
  const rows = docs.getByRole("listitem");
  await expect(rows).toHaveCount(5);
  await expect(rows.first()).toContainText("can’t be found");
  await expect(rows.nth(1)).toContainText("Docs migration");
  const reconnect = rows.first().getByRole("button", { name: /^Reconnect/ });
  await expect(reconnect).toBeInViewport();
  await page.keyboard.press(browserName === "webkit" ? "Alt+Tab" : "Tab");
  await expect(reconnect).toBeFocused();

  await productToggle.press("Enter");
  await expect(productToggle).toHaveAttribute("aria-expanded", "false");
  await expect(product).toHaveCount(0);
  await expect(rows).toHaveCount(5);
  await upNext.click();
  await needsYou.click();
  await expect(docsToggle).toHaveAttribute("aria-expanded", "true");
  await expect(productToggle).toHaveAttribute("aria-expanded", "false");
  await expect(needsYou).toHaveText("Needs you8");

  await page.keyboard.press("Escape");
  await openPanel(page);
  await expect(docsToggle).toHaveAttribute("aria-expanded", "false");
  await expect(productToggle).toHaveAttribute("aria-expanded", "true");
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);
});

test("live counts leave project disclosures in place until the panel reopens", async ({
  page,
}) => {
  const dialog = await openPanel(page);
  const product = dialog.getByRole("list", { name: "Product", exact: true });
  const toggle = dialog.getByRole("button", {
    name: /^Product \d+ notifications$/,
  });
  const review = product.getByRole("button", {
    name: "View Release checklist",
  });
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await review.focus();
  await addTeamRequest(page);
  await expect(toggle).toHaveAccessibleName("Product 4 notifications");
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(product.getByRole("listitem")).toHaveCount(4);
  await expect(review).toBeFocused();

  await page.keyboard.press("Escape");
  await openPanel(page);
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(product).toHaveCount(0);
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    fixture.state = {
      ...fixture.state,
      reviewRequests: fixture.state.reviewRequests?.filter(
        (row) => row.id !== "team",
      ),
    };
  });
  await expect(toggle).toHaveAccessibleName("Product 3 notifications");
  await expect(toggle).toHaveAttribute("aria-expanded", "false");
  await expect(product).toHaveCount(0);

  await page.keyboard.press("Escape");
  await openPanel(page);
  await expect(toggle).toHaveAttribute("aria-expanded", "true");
  await expect(product.getByRole("listitem")).toHaveCount(3);
});

test("each sync tab remembers its own scroll position while the panel is open", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.evaluate(() => {
    const state = structuredClone(window.attentionFixture.state);
    const waiting = state.reviewRequests!.find(
      (request) => request.id === "waiting",
    )!;
    for (let i = 0; i < 30; i++) {
      state.errors.push({
        source: `one:file-${i}`,
        error: `File ${i} needs review`,
      });
      state.reviewRequests!.push({
        ...waiting,
        id: `waiting-${i}`,
        resourceId: `guide-${i}`,
        title: `Team guide ${i}`,
      });
    }
    window.attentionFixture.state = state;
  });
  await expect(chip(page)).toHaveAccessibleName("Needs you, 34 items");
  const dialog = await openPanel(page);
  const needsYou = dialog.getByRole("tab", { name: /Needs you/ });
  const upNext = dialog.getByRole("tab", { name: /Up next/ });
  const list = dialog.getByRole("tabpanel");
  const scrollTop = () => list.evaluate((element) => element.scrollTop);
  await expect(upNext).toContainText("31");
  const product = dialog.getByRole("button", {
    name: "Product 33 notifications",
  });
  await expect(product).toHaveAttribute("aria-expanded", "false");
  await product.click();
  await expect(list).toHaveAttribute("data-fade", "true");
  await list.evaluate((element) => element.scrollTo(0, 400));
  await expect.poll(scrollTop).toBe(400);
  await needsYou.press("ArrowRight");
  await expect(upNext).toBeFocused();
  await expect.poll(scrollTop).toBe(0);
  await expect(list.getByRole("listitem").first()).toBeInViewport({ ratio: 1 });
  await upNext.evaluate((button) => {
    document.getElementById("sync-tab-panel")!.scrollTo(0, 160);
    button.dispatchEvent(
      new KeyboardEvent("keydown", { key: "ArrowLeft", bubbles: true }),
    );
  });
  await expect.poll(scrollTop).toBe(400);
  await needsYou.press("ArrowRight");
  await expect.poll(scrollTop).toBe(160);
});

test("Resolve opens the session that was edited in two places", async ({
  page,
}) => {
  const dialog = await openPanel(page);
  await dialog
    .getByRole("button", { name: "Resolve Implementation session" })
    .click();
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByText("Two session versions need a choice."),
  ).toBeVisible();
});

test("a request row opens Requests, and decided requests stay read-only in History", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await addTeamRequest(page);
  const dialog = await openPanel(page);
  await dialog
    .getByRole("button", { name: "Product 4 notifications" })
    .press("Enter");
  const row = dialog
    .locator(".sync-needs-row")
    .filter({ hasText: "Team notes" });
  await expect(row).toContainText("requested your review");
  await row.getByRole("button", { name: "Review Team notes" }).press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(viewButton(page, "Open")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await viewButton(page, "History").click();
  const history = reviews(page).getByRole("region", {
    name: "Requests",
    exact: true,
  });
  await expect(history.locator("tbody tr")).toHaveCount(1);
  await expect(
    history.getByRole("row", { name: /Project setup notes/ }),
  ).toContainText("Approved");
  await expect(reviews(page)).not.toContainText("Earlier writing guide");
  await history
    .getByRole("button", { name: "Project setup notes", exact: true })
    .click();
  const request = page.getByRole("region", {
    name: "Review details",
    exact: true,
  });
  await expect(
    request.getByRole("heading", { name: "Project setup notes", exact: true }),
  ).toBeVisible();
  await expect(request).toContainText("Approved");
  await expect(
    request.getByRole("button", { name: "Approve", exact: true }),
  ).toHaveCount(0);
  await expect(
    request.getByRole("button", { name: "Reject", exact: true }),
  ).toHaveCount(0);
  const mutations = await page.evaluate(() =>
    window.attentionFixture.calls.filter(
      (call) =>
        call.name === "governance_command" &&
        ["submit-draft", "refresh-draft", "decide", "dismiss"].includes(
          String(call.args?.action),
        ),
    ),
  );
  expect(mutations).toEqual([]);
});

test("a row that leaves the panel respects a Settings draft", async ({
  page,
}) => {
  await addTeamRequest(page);
  const settings = page.getByRole("region", { name: "Settings", exact: true });
  const openSettings = page.getByRole("button", {
    name: "Settings",
    exact: true,
  });
  await openSettings.click();
  await settings
    .getByRole("button", { name: "Sync & startup", exact: true })
    .click();
  const interval = settings.getByRole("button", { name: "5 min", exact: true });
  await interval.click();

  const openRequests = async () => {
    await chip(page).press("Enter");
    await panel(page)
      .getByRole("button", { name: "Product 4 notifications" })
      .press("Enter");
    await panel(page)
      .getByRole("button", { name: "Review Team notes" })
      .press("Enter");
  };
  const guard = page.getByRole("dialog", { name: "Save your changes?" });
  await openRequests();
  await guard.getByRole("button", { name: "Stay", exact: true }).press("Enter");
  await expect(interval).toHaveAttribute("aria-pressed", "true");
  await expect(chip(page)).toBeFocused();

  await openRequests();
  await guard
    .getByRole("button", { name: "Discard", exact: true })
    .press("Enter");
  await expect(viewButton(page, "Open")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await openSettings.click();
  await page.keyboard.press("Escape");
  await expect(reviews(page)).toBeVisible();
});

test("signing in preserves a Settings draft until the user chooses Save", async ({
  page,
}) => {
  const settings = page.getByRole("region", { name: "Settings", exact: true });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settings
    .getByRole("button", { name: "Sync & startup", exact: true })
    .click();
  const interval = settings.getByRole("button", { name: "5 min", exact: true });
  await interval.click();
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    fixture.state = {
      ...fixture.state,
      sync: {
        online: false,
        reason: "signedOut",
        error: "401: Sign in required",
      },
    };
  });
  await expect(chip(page)).toHaveText("Signed out");
  const signIn = async () => {
    await chip(page).press("Enter");
    await panel(page)
      .getByRole("button", { name: "Sign in", exact: true })
      .press("Enter");
  };
  const writes = () =>
    page.evaluate(() =>
      window.attentionFixture.calls.filter(
        ({ name }) => name === "configure" || name === "sign_out",
      ),
    );
  const guard = page.getByRole("dialog", { name: "Save your changes?" });
  await signIn();
  await guard.getByRole("button", { name: "Stay", exact: true }).press("Enter");
  await expect(interval).toHaveAttribute("aria-pressed", "true");
  expect(await writes()).toEqual([]);
  await expect(chip(page)).toBeFocused();
  await signIn();
  await guard.getByRole("button", { name: "Save", exact: true }).press("Enter");
  await expect.poll(writes).toMatchObject([
    { name: "configure", args: { config: { syncMinutes: 5 } } },
    { name: "sign_out", args: { signInAgain: true } },
  ]);
  await expect(settings).toHaveCount(0);
});

test("View details explains a failed Sign in and keeps cached project rows hidden", async ({
  page,
}) => {
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    fixture.state = {
      ...fixture.state,
      sync: {
        online: false,
        reason: "signedOut",
        error: "401: Sign in required",
      },
    };
    fixture.fail = { sign_out: "Keychain is locked" };
  });
  await expect(chip(page)).toHaveText("Signed out");
  const dialog = await openPanel(page);
  await dialog.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText("Couldn’t start sign-in");
  await page.getByRole("button", { name: "View details", exact: true }).click();
  const issue = dialog.getByRole("listitem");
  await expect(issue).toHaveCount(1);
  await expect(issue).toContainText("Keychain is locked");
  await issue.getByRole("button", { name: /Dismiss/ }).click();
  await expect(dialog.getByRole("tablist")).toHaveCount(0);
  await expect(
    dialog.getByRole("button", { name: "Sign in", exact: true }),
  ).toBeEnabled();
});

test("a failed action raises an error toast and a row you can dismiss", async ({
  page,
}) => {
  await page.evaluate(() => {
    window.attentionFixture.fail = { sync_now: "Cloud refused the request" };
  });
  const dialog = await openPanel(page);
  await dialog.getByRole("button", { name: "Sync now", exact: true }).click();
  const toast = page
    .getByRole("alert")
    .filter({ hasText: "Couldn’t request sync" });
  await expect(toast).toBeVisible();
  await expect(page.getByText("Sync requested")).toHaveCount(0);
  const row = dialog
    .locator(".sync-needs-row")
    .filter({ hasText: "Couldn’t request sync" });
  await expect(row).toContainText("Cloud refused the request");
  await expect(dialog.locator(".sync-needs-row").first()).toHaveText(
    /^Couldn’t request sync/,
  );
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 5 items");
  await row
    .getByRole("button", { name: "Dismiss Couldn’t request sync" })
    .click();
  await expect(row).toHaveCount(0);
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 4 items");
});

for (const closePanel of [false, true]) {
  test(`View details reveals the sync error when Up next was ${closePanel ? "closed" : "open"}`, async ({
    page,
  }) => {
    await page.evaluate(() => {
      const fixture = window.attentionFixture;
      fixture.fail = { sync_now: "Cloud refused the request" };
      fixture.state = {
        ...fixture.state,
        projects: [
          ...fixture.state.projects,
          ...["Web", "Design", "Tools"].map((name) => ({
            id: `missing-${name}`,
            name,
            path: `/synthetic/${name.toLowerCase()}`,
            role: "owner" as const,
            folderState: "reconnect" as const,
          })),
        ],
      };
    });
    const dialog = await openPanel(page);
    await dialog.getByRole("tab", { name: /Up next/ }).click();
    await dialog.getByRole("button", { name: "Sync now" }).click();
    const details = page.getByRole("button", {
      name: "View details",
      exact: true,
    });
    await expect(details).toBeVisible();
    await expect(dialog.getByRole("tab", { name: /Up next/ })).toHaveAttribute(
      "aria-selected",
      "true",
    );
    if (closePanel) {
      await dialog.getByRole("button", { name: "Close sync status" }).click();
      await expect(dialog).toHaveCount(0);
    }
    await details.click();
    await expect(
      dialog.getByRole("tab", { name: /Needs you/ }),
    ).toHaveAttribute("aria-selected", "true");
    const rows = dialog.getByRole("listitem");
    await expect(rows.nth(2)).toContainText("can’t be found");
    await expect(dialog.getByText("Cloud refused the request")).toBeInViewport({
      ratio: 1,
    });
    await expect
      .poll(() =>
        dialog.evaluate((element) => element.contains(document.activeElement)),
      )
      .toBe(true);
    await page.keyboard.press("Escape");
    await expect(chip(page)).toBeFocused();
  });
}

test("a failed status read keeps its row and Retry reads again", async ({
  page,
}) => {
  const errors: string[] = [];
  page.on("pageerror", (error) => errors.push(error.message));
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 4 items");
  await page.evaluate(() => {
    const internals = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (name: string, args?: unknown) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    internals.invoke = async (name, args) => {
      if (name === "snapshot") throw "Snapshot unavailable";
      return invoke(name, args);
    };
  });
  const dialog = await openPanel(page);
  const row = dialog
    .locator(".sync-needs-row")
    .filter({ hasText: "Couldn’t refresh sync status" });
  await expect(row).toContainText("Snapshot unavailable");
  await row
    .getByRole("button", { name: "Retry Couldn’t refresh sync status" })
    .click();
  await expect(row).toBeVisible();
  await page.waitForTimeout(300);
  expect(errors).toEqual([]);
});

test("account diagnostics live in Settings, not in the panel", async ({
  page,
}) => {
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    fixture.state = {
      ...fixture.state,
      errors: [
        ...fixture.state.errors,
        {
          source: "history:unattributed:/Users/me/.codex/sessions/a.jsonl",
          error: "Session history has no matching account",
        },
      ],
    };
  });
  const dialog = await openPanel(page);
  await expect(dialog.locator(".sync-needs-row")).toHaveCount(4);
  await expect(dialog).not.toContainText("no matching account");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  const settings = page.getByRole("region", { name: "Settings", exact: true });
  await settings
    .getByRole("button", { name: "Sync & startup", exact: true })
    .click();
  const diagnostics = settings.locator(".settings-diagnostics");
  await expect(diagnostics).toContainText("Diagnostics");
  await expect(diagnostics).toContainText(
    "1 session history issue from the last sync",
  );
  const logs = diagnostics.getByRole("button", { name: "View logs" });
  await expect(logs).toHaveAttribute("aria-expanded", "false");
  await logs.click();
  const list = diagnostics.getByRole("list");
  await expect(list).toContainText("Session history has no matching account");
  await expect(list).toContainText("/Users/me/.codex/sessions/a.jsonl");
  await diagnostics.getByRole("button", { name: "Hide logs" }).click();
  await expect(list).toHaveCount(0);
  const accessibility = await new AxeBuilder({ page })
    .include(".settings-diagnostics")
    .analyze();
  expect(accessibility.violations).toEqual([]);
});

test("unindexed files offer their source path and Retry requests a full scan", async ({
  page,
}) => {
  await page.evaluate(() => {
    const fixture = window.attentionFixture;
    fixture.state = {
      ...fixture.state,
      errors: [
        {
          source: "one:product-source:scan:/Users/test/chats/big.jsonl",
          error: "Session exceeds 128 MB; source preserved",
        },
        {
          source: "two:scan:/Users/test/chats/fixed.jsonl",
          error: "Unknown or corrupt native transcript; source preserved",
        },
      ],
      resources: [],
      bindings: [],
      conflicts: [],
      outbox: [],
      drafts: [],
      reviewRequests: [],
    };
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (path: string) =>
          fixture.calls.push({ name: "clipboard", args: { path } }),
      },
    });
  });
  const dialog = await openPanel(page);
  await dialog
    .getByRole("button", { name: "Copy path ~/chats/big.jsonl" })
    .click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.attentionFixture.calls.filter(
          (call) => call.name === "clipboard",
        ),
      ),
    )
    .toEqual([
      { name: "clipboard", args: { path: "/Users/test/chats/big.jsonl" } },
    ]);
  await dialog
    .getByRole("button", { name: "Retry ~/chats/fixed.jsonl" })
    .click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.attentionFixture.calls.filter((call) =>
          ["sync_now", "retry_uploads", "rescan_project"].includes(call.name),
        ),
      ),
    )
    .toEqual([{ name: "rescan_project", args: { projectId: "two" } }]);
});

test("View details brings a failed retry into view when the same error is below other reviews", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const cause = "Upload service unavailable";
  await page.evaluate((cause) => {
    const fixture = window.attentionFixture;
    const { reviewRequests, outbox } = fixture.state;
    fixture.state = {
      ...fixture.state,
      reviewRequests: Array.from({ length: 20 }, (_, i) => ({
        ...reviewRequests![0],
        id: `request-${i}`,
        resourceId: `document-${i}`,
        title: `Document ${i}`,
      })),
      outbox: [{ ...outbox[1], error: String(new Error(cause)) }],
    };
    fixture.fail = { retry_uploads: cause };
  }, cause);
  await expect(chip(page)).toHaveAccessibleName("Needs you, 24 items");
  const dialog = await openPanel(page);
  await dialog
    .getByRole("button", { name: "Product 23 notifications" })
    .click();
  await dialog
    .getByRole("button", { name: "Retry project uploads for Docs" })
    .click();
  await page.getByRole("button", { name: "View details", exact: true }).click();
  const issue = dialog.getByRole("listitem").filter({
    hasText: "Couldn’t retry uploads",
  });
  await expect(
    issue.getByText(String(new Error(cause)), { exact: true }),
  ).toBeInViewport({ ratio: 1 });
});
