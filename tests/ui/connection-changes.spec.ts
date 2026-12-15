import { join } from "node:path";
import { expect, test, type Page } from "./support/test.js";
import { settingsCalls, settingsFixture } from "./fixtures/settings.js";
import {
  claude,
  connectionRevertFixture,
  cursor,
  deleted,
  jamieCursor,
  manyChanges,
  manySkips,
  resourceId,
  revertRequests,
  revertScene,
  type RevertService,
} from "./fixtures/connection-reverts.js";

async function capture(page: Page, state: string) {
  const directory = process.env.ORKA_CAPTURE_DIR;
  const helper = process.env.ORKA_CAPTURE_HELPER;
  if (!directory || !helper) return;
  const revision = process.env.ORKA_CAPTURE_REVISION ?? "";
  const side = process.env.ORKA_CAPTURE_SIDE ?? "";
  const { capturePage } = await import(helper);
  await capturePage(page, {
    path: join(
      directory,
      `desktop-${side}-${revision.slice(0, 12)}-${state}.png`,
    ),
    side,
    revision,
    surface: "desktop",
    state,
    fixture: "synthetic-connection-reverts-v1",
    theme: "desktop-dark",
    expectedVisible: [
      state.includes("dialog")
        ? ".connection-changes-dialog"
        : ".settings-panel",
    ],
  });
}

async function settingsPage(
  page: Page,
  section: "Connections" | "Members",
  service?: RevertService,
  options: Parameters<typeof settingsFixture>[1] = {},
) {
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  if (service) await connectionRevertFixture(page, service);
  const settings = await settingsFixture(page, options);
  await settings.getByRole("button", { name: section, exact: true }).click();
  return settings;
}

const changes = (page: Page) =>
  page.getByRole("region", {
    name: "Changes from cloud connections",
    exact: true,
  });
const review = (page: Page) =>
  page.getByRole("dialog", { name: "Revert connection changes" });
const reviewRow = (page: Page, name: string) =>
  changes(page)
    .getByRole("listitem")
    .filter({ hasText: name })
    .getByRole("button", { name: "Revert changes…" });
const madeMeanwhile =
  "Changes made while you review show when you open the review again.";
const applied = async (page: Page) =>
  (await revertRequests(page)).filter((request) => request.action === "apply");

/**
 * Waits three frames, so effects the last render scheduled have checked the
 * service and rendered. A section that should stay hidden would show by then.
 */
const settle = (page: Page) =>
  page.evaluate(
    () =>
      new Promise((done) =>
        requestAnimationFrame(() =>
          requestAnimationFrame(() => requestAnimationFrame(done)),
        ),
      ),
  );

async function scrollToEnd(page: Page) {
  await page
    .locator(".settings-panel")
    .evaluate((panel) => panel.scrollTo(0, panel.scrollHeight));
}

test("Connections and Members pages before and after", async ({ page }) => {
  await settingsPage(page, "Connections", revertScene());
  await scrollToEnd(page);
  await capture(page, "connections-page");
  await page.getByRole("button", { name: "Members", exact: true }).click();
  await expect(page.getByText("Jamie Rivera").first()).toBeVisible();
  await scrollToEnd(page);
  await capture(page, "members-page");
});

test("a service without connection reverts shows nothing new", async ({
  page,
}) => {
  const settings = await settingsPage(page, "Connections");
  await expect(
    settings.getByRole("heading", { name: "Connect or reconnect" }),
  ).toBeVisible();
  await settle(page);
  await expect(changes(page)).toHaveCount(0);
  await settings.getByRole("button", { name: "Members", exact: true }).click();
  await expect(settings.getByText("Jamie Rivera").first()).toBeVisible();
  await settle(page);
  await expect(changes(page)).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args?.action === "connection-revert",
    ),
  ).toEqual([]);
});

test("Settings → Connections reverts this account's connection changes and lists the skips", async ({
  page,
}) => {
  await settingsPage(page, "Connections", revertScene());
  const section = changes(page);
  await expect(section).toContainText("Only me items aren’t included.");
  const rows = section.getByRole("listitem");
  // Jamie's connection is left to project settings.
  await expect(rows).toHaveCount(3);
  await expect(rows.nth(0)).toContainText("Cursor");
  await expect(rows.nth(0)).toContainText("Orka, Website");
  await expect(rows.nth(1)).toContainText("ClaudeOrka · Revoked");
  // The service keeps a deleted connection's changes without its name.
  await expect(rows.nth(2)).toContainText("ConnectionOrka · Revoked");

  const opener = reviewRow(page, "Orka, Website");
  await opener.click();
  const dialog = review(page);
  await expect(
    dialog.getByRole("heading", { name: "Preview changes" }),
  ).toBeVisible();
  await expect(dialog).toContainText("Cursor · Orka, Website");
  await expect(dialog.getByRole("status")).toHaveText(
    "5 changes can be reverted · 2 skipped",
  );
  const ready = dialog.getByRole("list", { name: "Changes to revert" });
  await expect(ready.getByRole("checkbox", { checked: true })).toHaveCount(5);
  const long = ready.getByText(/^Release checklist/);
  await expect(long).toHaveAttribute("title", /needs truncating/);
  expect(
    await long.evaluate((title) => title.scrollWidth > title.clientWidth),
  ).toBe(true);
  await expect(
    ready.getByRole("listitem").filter({ hasText: "Website copy" }),
  ).toContainText("Memory · Restore revision 2 · Website");
  await expect(
    ready.getByRole("listitem").filter({ hasText: "Onboarding plan" }),
  ).toContainText("Plan · Remove the created item · Orka");
  const skipped = dialog.getByRole("group", { name: "Skipped changes" });
  await expect(
    skipped.getByRole("list", { name: "Edited since this change · 1" }),
  ).toHaveText("Team conventionsInstructions · Orka");
  await expect(
    skipped.getByRole("list", {
      name: "Resolve the open conflict before reverting · 1",
    }),
  ).toHaveText("Launch retroMemory · Orka");

  await ready.getByRole("checkbox", { name: /Website copy/ }).uncheck();
  await capture(page, "dialog-preview");
  await dialog.getByRole("button", { name: "Revert 4 changes…" }).click();
  await expect(
    dialog.getByRole("heading", { name: "Confirm revert" }),
  ).toBeFocused();
  await expect(dialog).toContainText(
    "Revert 4 selected changes in Orka? The service skips items edited or made unavailable after this preview.",
  );
  await expect(dialog.locator(".connection-changes-effects li")).toHaveText([
    "2 items go back to an earlier version",
    "1 item the connection created is removed",
    "1 deleted item is restored",
  ]);
  await capture(page, "dialog-confirm");
  await dialog
    .getByRole("button", { name: "Revert 4 changes", exact: true })
    .click();
  await expect(
    dialog.getByRole("heading", { name: "Revert results" }),
  ).toBeFocused();
  await expect(dialog.getByRole("status")).toHaveText("3 reverted · 1 skipped");
  const outcomes = dialog.getByRole("list", { name: "Revert outcomes" });
  // Someone edited it after the preview, so the service skipped it.
  await expect(
    outcomes.getByRole("listitem").filter({ hasText: "Pricing notes" }),
  ).toContainText("Memory · Edited since this change · Orka");
  await expect(
    outcomes.getByRole("listitem").filter({ hasText: "Deploy skill" }),
  ).toContainText("Skill · Reverted");
  // What the preview skipped stays in view.
  await expect(
    dialog
      .getByRole("group", { name: "Skipped in the preview" })
      .getByRole("listitem"),
  ).toHaveText([
    "Team conventionsInstructions · Orka",
    "Launch retroMemory · Orka",
  ]);
  await capture(page, "dialog-results");
  expect(await applied(page)).toEqual([
    {
      action: "apply",
      projectId: "one",
      connectionId: cursor,
      requestId: expect.stringMatching(/^[0-9a-f-]{36}$/),
      items: [1, 2, 3, 4].map((n) => ({
        resourceId: resourceId(n),
        expectedRevision: n === 3 ? 5 : 3,
      })),
    },
  ]);
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(dialog).toHaveCount(0);
  await expect(opener).toBeFocused();
});

test("trying again after an unanswered revert replays it instead of reverting twice", async ({
  page,
}) => {
  await settingsPage(
    page,
    "Connections",
    revertScene({ loseFirstApply: true }),
  );
  // The connection was revoked; its changes can still be reverted.
  await reviewRow(page, "Claude").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "1 change can be reverted · 0 skipped",
  );
  await dialog.getByRole("button", { name: "Revert 1 change…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 1 change", exact: true })
    .click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "Couldn’t confirm the revert: The service didn’t answer. Try again. Changes already reverted aren’t reverted twice.",
  );
  // The lost request may have reverted them, so the preview is out of date.
  await expect(
    dialog.getByRole("button", { name: "Back", exact: true }),
  ).toBeDisabled();
  await capture(page, "dialog-unconfirmed");
  await dialog.getByRole("button", { name: "Try again" }).click();
  await expect(dialog.getByRole("status")).toHaveText("1 reverted · 0 skipped");
  const [first, retry] = await applied(page);
  expect(retry).toEqual(first);
  expect(first).toMatchObject({ connectionId: claude });
});

test("a refused revert shows what it reverted before it stopped, without a retry that can't help", async ({
  page,
}) => {
  const scene = revertScene({
    failApply: { after: 1, error: "403: not_member: Project access denied" },
  });
  scene.changes[`one/${cursor}`] = manyChanges(150);
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await dialog.getByRole("button", { name: "Revert 150 changes…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 150 changes", exact: true })
    .click();
  await expect(
    dialog.getByRole("heading", { name: "Revert results" }),
  ).toBeFocused();
  await expect(dialog.getByRole("alert")).toHaveText(
    "You can no longer revert these changes: Project access denied. It stopped with 50 changes left.",
  );
  await expect(dialog.getByRole("status")).toHaveText(
    "100 reverted · 0 skipped",
  );
  await expect(
    dialog.getByRole("list", { name: "Revert outcomes" }).getByRole("listitem"),
  ).toHaveCount(100);
  await expect(dialog.getByRole("button", { name: "Try again" })).toHaveCount(
    0,
  );
  await capture(page, "dialog-stopped");
  await dialog.getByRole("button", { name: "Done" }).click();
  await expect(dialog).toHaveCount(0);
});

test("a revert that stops midway shows what it reverted and finishes when tried again", async ({
  page,
}) => {
  const scene = revertScene({
    failApply: { after: 1, error: "503: Service unavailable", once: true },
  });
  scene.changes[`one/${cursor}`] = manyChanges(150);
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await dialog.getByRole("button", { name: "Revert 150 changes…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 150 changes", exact: true })
    .click();
  await expect(dialog.getByRole("alert")).toHaveText(
    "Couldn’t confirm the revert: Service unavailable. Try again. Changes already reverted aren’t reverted twice.",
  );
  // What's left to revert is counted once, and so is what's done.
  await expect(dialog).toContainText(
    "Revert the remaining 50 selected changes in Orka?",
  );
  await expect(dialog.locator(".connection-changes-effects li")).toHaveText([
    "50 items go back to an earlier version",
  ]);
  await expect(dialog.getByRole("status")).toHaveText(
    "So far: 100 reverted · 0 skipped",
  );
  const outcomes = dialog
    .getByRole("list", { name: "Revert outcomes" })
    .getByRole("listitem");
  await expect(outcomes).toHaveCount(100);
  await capture(page, "dialog-partial");
  await dialog.getByRole("button", { name: "Try again" }).click();
  await expect(
    dialog.getByRole("heading", { name: "Revert results" }),
  ).toBeFocused();
  await expect(dialog.getByRole("status")).toHaveText(
    "150 reverted · 0 skipped",
  );
  await expect(outcomes).toHaveCount(150);
  await dialog.getByRole("button", { name: "Done" }).click();
  // With nothing in flight any more, Settings closes without asking.
  await page.evaluate(() =>
    (window as any).settingsEmit("settings-close-requested", "close"),
  );
  await expect
    .poll(async () =>
      (await settingsCalls(page))
        .filter((call) => call.command === "finish_settings_close")
        .map((call) => call.args.quit),
    )
    .toEqual([false]);
});

test("Settings asks before closing while a revert is in flight", async ({
  page,
}) => {
  await settingsPage(page, "Connections", revertScene({ pending: "apply" }));
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await dialog.getByRole("button", { name: /^Revert \d+ changes…$/ }).click();
  const finished = async () =>
    (await settingsCalls(page))
      .filter((call) => call.command === "finish_settings_close")
      .map((call) => call.args.quit);
  // A close request can arrive before the next render, so the guard turns on as the revert starts.
  await dialog
    .getByRole("button", { name: /^Revert \d+ changes$/ })
    .evaluate((button: HTMLButtonElement) => {
      button.click();
      (window as any).settingsEmit("settings-close-requested", "close");
    });
  const guard = page.getByRole("dialog", {
    name: "Leave before the revert finishes?",
  });
  await expect(guard).toContainText(
    "Some changes may already be reverted. To check, review the connection again.",
  );
  await expect(
    guard.getByRole("button", { name: "Leave and check later" }),
  ).toBeVisible();
  await expect(guard.getByRole("button", { name: "Save" })).toHaveCount(0);
  expect(
    await page.evaluate(
      () =>
        !window.dispatchEvent(new Event("beforeunload", { cancelable: true })),
    ),
  ).toBe(true);
  await guard.getByRole("button", { name: "Stay" }).click();
  await expect(guard).toHaveCount(0);
  await expect(
    dialog.getByRole("button", { name: "Reverting changes…" }),
  ).toBeVisible();
  expect(await finished()).toEqual([]);
  await page.evaluate(() =>
    (window as any).settingsEmit("settings-close-requested", "quit"),
  );
  await guard.getByRole("button", { name: "Leave and check later" }).click();
  await expect.poll(finished).toEqual([true]);
});

test("Settings dims the review behind its guard and closes once the revert finishes", async ({
  page,
}) => {
  await settingsPage(page, "Connections", revertScene({ pending: "apply" }));
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await dialog.getByRole("button", { name: /^Revert \d+ changes…$/ }).click();
  await dialog.getByRole("button", { name: /^Revert \d+ changes$/ }).click();
  await expect(
    dialog.getByRole("button", { name: "Reverting changes…" }),
  ).toBeDisabled();
  await page.evaluate(() =>
    (window as any).settingsEmit("settings-close-requested", "close"),
  );
  const guard = page.getByRole("dialog", {
    name: "Leave before the revert finishes?",
  });
  await expect(guard).toBeVisible();
  // The guard's scrim lies between the review and the guard.
  const [reviewLayer, scrimLayer, guardLayer] = await page.evaluate(() => {
    const guardFrame = document.querySelector(".settings-confirm")!;
    return [
      document.querySelector(".connection-changes-dialog")!,
      guardFrame.previousElementSibling!,
      guardFrame,
    ].map((element) => Number(getComputedStyle(element).zIndex));
  });
  expect(scrimLayer).toBeGreaterThan(reviewLayer);
  expect(guardLayer).toBeGreaterThan(scrimLayer);
  await capture(page, "dialog-leave-guard");
  await page.evaluate(() =>
    (window as any).connectionReverts.controls.release(),
  );
  // The guard no longer applies, so the close it held back goes ahead.
  await expect(guard).toHaveCount(0);
  await expect
    .poll(async () =>
      (await settingsCalls(page))
        .filter((call) => call.command === "finish_settings_close")
        .map((call) => call.args.quit),
    )
    .toEqual([false]);
});

test("a revert that fails while Settings waits to close keeps Settings open", async ({
  page,
}) => {
  const scene = revertScene({
    pending: "apply",
    failApply: { after: 1, error: "403: not_member: Project access denied" },
  });
  scene.changes[`one/${cursor}`] = manyChanges(150);
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await dialog.getByRole("button", { name: "Revert 150 changes…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 150 changes", exact: true })
    .click();
  await expect(
    dialog.getByRole("button", { name: "Reverting changes…" }),
  ).toBeDisabled();
  await page.evaluate(() =>
    (window as any).settingsEmit("settings-close-requested", "close"),
  );
  const guard = page.getByRole("dialog", {
    name: "Leave before the revert finishes?",
  });
  await expect(guard).toBeVisible();
  await page.evaluate(() =>
    (window as any).connectionReverts.controls.release(),
  );
  // The revert stopped, so Settings stays open to show why.
  await expect(guard).toHaveCount(0);
  await expect(dialog).toContainText(
    "You can no longer revert these changes: Project access denied. It stopped with 50 changes left.",
  );
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.command === "finish_settings_close",
    ),
  ).toEqual([]);
  await capture(page, "dialog-guard-failed");
});

test("a refused preview explains itself without a retry that can't help", async ({
  page,
}) => {
  await settingsPage(
    page,
    "Connections",
    revertScene({ previewError: "403: not_member: Project access denied" }),
  );
  await reviewRow(page, "Claude").click();
  const dialog = review(page);
  await expect(dialog.getByRole("alert")).toHaveText(
    "Couldn’t check the changes: Project access denied.",
  );
  await expect(dialog.getByRole("button", { name: "Try again" })).toHaveCount(
    0,
  );
});

test("one review offers at most 500 changes and reverts them 100 at a time", async ({
  page,
}) => {
  const scene = revertScene();
  scene.changes[`one/${cursor}`] = manyChanges(650);
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "500 changes can be reverted · 0 skipped",
  );
  await expect(dialog).toContainText(
    "There are more changes than one review shows. Revert these, then review the rest.",
  );
  await expect(dialog).not.toContainText(madeMeanwhile);
  await capture(page, "dialog-limit");
  await dialog.getByRole("button", { name: "Revert 500 changes…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 500 changes", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toHaveText(
    "500 reverted · 0 skipped",
  );
  const requests = await applied(page);
  expect(requests.map((request) => request.items.length)).toEqual([
    100, 100, 100, 100, 100,
  ]);
  expect(new Set(requests.map((request) => request.requestId)).size).toBe(5);

  // The same dialog reviews the rest from where it stopped, without starting over.
  const previews = async () =>
    (await revertRequests(page)).filter(
      (request) => request.action === "preview",
    );
  const before = (await previews()).length;
  await capture(page, "dialog-review-more");
  await expect(dialog).toContainText(madeMeanwhile);
  // The connection writes a new item meanwhile. Its random ID lands before
  // where the review stopped, so only a new review finds it.
  await page.evaluate(
    ([key, written]) =>
      (window as any).connectionReverts.service.changes[key].unshift(written),
    [
      `one/${cursor}`,
      {
        ...manyChanges(1)[0],
        resourceId: resourceId(1),
        title: "Written meanwhile",
      },
    ] as const,
  );
  await dialog.getByRole("button", { name: "Review more changes" }).click();
  await expect(
    dialog.getByRole("heading", { name: "Preview changes" }),
  ).toBeFocused();
  await expect(dialog.getByRole("status")).toHaveText(
    "150 changes can be reverted · 0 skipped",
  );
  expect(
    (await previews()).slice(before).map((request) => request.afterResourceId),
  ).toEqual([resourceId(599), resourceId(699)]);
  await capture(page, "dialog-continued");
  await expect(dialog).toContainText(madeMeanwhile);
  await expect(dialog).not.toContainText("Written meanwhile");

  // A new review starts over, so it also catches changes made meanwhile.
  await dialog.getByRole("button", { name: "Cancel" }).click();
  await reviewRow(page, "Orka, Website").click();
  await expect(review(page).getByRole("status")).toHaveText(
    "151 changes can be reverted · 500 skipped",
  );
  await expect(review(page)).toContainText("Written meanwhile");
  await expect(review(page)).not.toContainText(madeMeanwhile);
});

test("a review checks further past 10,000 changes from where it stopped", async ({
  page,
}) => {
  const scene = revertScene();
  scene.changes[`one/${cursor}`] = [...manySkips(10_050), ...manyChanges(1)];
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "0 changes can be reverted · 10,000 skipped",
  );
  await expect(dialog).toContainText(
    "Each check reads up to 10,000 recorded changes per connection, and there are more to check.",
  );
  await expect(
    dialog.getByRole("button", { name: "Revert changes…" }),
  ).toBeDisabled();
  await capture(page, "dialog-check-further");
  const previews = async () =>
    (await revertRequests(page)).filter(
      (request) => request.action === "preview",
    );
  const before = (await previews()).length;
  await dialog.getByRole("button", { name: "Check further" }).press("Enter");
  await expect(dialog.getByRole("status")).toHaveText(
    "1 change can be reverted · 10,050 skipped",
  );
  await expect(
    dialog.getByRole("button", { name: "Check further" }),
  ).toHaveCount(0);
  await expect(
    dialog.getByRole("heading", { name: "Preview changes" }),
  ).toBeFocused();
  await expect(dialog).toContainText(madeMeanwhile);
  const further = (await previews()).slice(before);
  expect(further).toHaveLength(1);
  expect(further[0]?.afterResourceId).toBe(resourceId(5_000 + 9_999));
  await dialog.getByRole("button", { name: "Revert 1 change…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 1 change", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toHaveText("1 reverted · 0 skipped");
});

test("Revert waits while a further check has failed", async ({ page }) => {
  const scene = revertScene();
  scene.changes[`one/${cursor}`] = [...manyChanges(10), ...manySkips(10_050)];
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "10 changes can be reverted · 9,990 skipped",
  );
  await page.evaluate(() => {
    (window as any).connectionReverts.service.previewError =
      "503: Service unavailable";
  });
  await dialog.getByRole("button", { name: "Check further" }).click();
  await expect(dialog.getByRole("alert")).toContainText(
    "Couldn’t check the changes: Service unavailable.",
  );
  await capture(page, "dialog-further-failed");
  // The list is hidden behind the error, so nothing can be reverted from it.
  await expect(
    dialog.getByRole("button", { name: "Revert 10 changes…" }),
  ).toBeDisabled();
  await dialog.getByRole("button", { name: "Try again" }).click();
  await expect(dialog.getByRole("status")).toHaveText(
    "10 changes can be reverted · 10,050 skipped",
  );
  await expect(
    dialog.getByRole("button", { name: "Revert 10 changes…" }),
  ).toBeEnabled();
});

test("closing a review stops its check, and reopening checks once", async ({
  page,
}) => {
  const scene = revertScene({ previewDelay: 40 });
  scene.changes[`one/${cursor}`] = manySkips(3_000);
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  const previews = async () =>
    (await revertRequests(page)).filter(
      (request) => request.action === "preview",
    ).length;
  await reviewRow(page, "Orka, Website").click();
  await expect.poll(previews).toBeGreaterThan(3);
  await review(page).getByRole("button", { name: "Cancel" }).click();
  const stopped = await previews();
  await reviewRow(page, "Orka, Website").click();
  await expect(review(page).getByRole("status")).toHaveText(
    "0 changes can be reverted · 3,000 skipped",
  );
  // One full check is 31 pages; the closed one sent at most one more after closing.
  expect(await previews()).toBeLessThanOrEqual(stopped + 1 + 31);
});

test("a review says which project it couldn't check, and why", async ({
  page,
}) => {
  await settingsPage(
    page,
    "Connections",
    revertScene({ refusePreview: "two" }),
  );
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "4 changes can be reverted · 2 skipped",
  );
  await expect(dialog).toContainText(
    "Couldn’t check Website: Project access denied.",
  );
});

test("a review reaches changes past thousands of skips and can list every one", async ({
  page,
}) => {
  const scene = revertScene();
  // Earlier reverts left 2,100 skips ahead of the changes still to revert.
  scene.changes[`one/${cursor}`] = [...manySkips(2_100), ...manyChanges(3)];
  scene.changes[`two/${cursor}`] = [];
  await settingsPage(page, "Connections", scene);
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "3 changes can be reverted · 2,100 skipped",
  );
  const skipped = dialog.getByRole("group", { name: "Skipped changes" });
  const edited = skipped
    .getByRole("list", { name: "Edited since this change · 2,100" })
    .getByRole("listitem");
  await expect(edited).toHaveText([
    "Edited memory 1Memory · Orka",
    "Edited memory 2Memory · Orka",
    "Edited memory 3Memory · Orka",
  ]);
  const showAll = skipped.getByRole("button", { name: "Show all 2,100" });
  await expect(showAll).toHaveAttribute("aria-expanded", "false");
  await showAll.scrollIntoViewIfNeeded();
  await capture(page, "dialog-skips");
  await showAll.focus();
  await page.keyboard.press("Enter");
  const showFewer = skipped.getByRole("button", { name: "Show fewer" });
  await expect(showFewer).toBeFocused();
  await expect(showFewer).toHaveAttribute("aria-expanded", "true");
  await expect(edited).toHaveCount(2_100);
  await expect(edited.last()).toHaveText("Edited memory 2100Memory · Orka");
  await edited.last().scrollIntoViewIfNeeded();
  await capture(page, "dialog-skips-all");
  await page.keyboard.press("Enter");
  await expect(edited).toHaveCount(3);
  await expect(showAll).toBeFocused();

  // The results list every skip too.
  await dialog.getByRole("button", { name: "Revert 3 changes…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 3 changes", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toHaveText("3 reverted · 0 skipped");
  const afterwards = dialog.getByRole("group", {
    name: "Skipped in the preview",
  });
  await afterwards.getByRole("button", { name: "Show all 2,100" }).click();
  await expect(afterwards.getByRole("listitem")).toHaveCount(2_100);
});

for (const role of ["owner", "admin"] as const)
  test(`an ${role} reverts a member's connection changes from project settings`, async ({
    page,
  }) => {
    await settingsPage(page, "Members", revertScene(), { role });
    const seats = changes(page).getByRole("listitem");
    await expect(seats).toHaveCount(2);
    await expect(seats.filter({ hasText: "Morgan Taylor" })).toContainText(
      "3 connections",
    );
    const jamie = seats.filter({ hasText: "Jamie Rivera" });
    await expect(jamie).toContainText("1 connection");
    if (role === "owner") await capture(page, "members-seats");
    await jamie.getByRole("button", { name: "Revert changes…" }).click();
    const dialog = review(page);
    await expect(dialog).toContainText("Jamie Rivera · Orka");
    await expect(dialog.getByRole("status")).toHaveText(
      "2 changes can be reverted · 0 skipped",
    );
    await dialog.getByRole("button", { name: "Revert 2 changes…" }).click();
    await dialog
      .getByRole("button", { name: "Revert 2 changes", exact: true })
      .click();
    await expect(dialog.getByRole("status")).toHaveText(
      "2 reverted · 0 skipped",
    );
    expect(await applied(page)).toMatchObject([
      { projectId: "one", connectionId: jamieCursor },
    ]);
  });

test("seat rows keep members' names whole in the smallest window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await settingsPage(page, "Members", revertScene());
  const seats = changes(page).getByRole("listitem");
  await expect(seats).toHaveCount(2);
  for (const [name, count] of [
    ["Morgan Taylor", "3 connections"],
    ["Jamie Rivera", "1 connection"],
  ]) {
    const seat = seats.filter({ hasText: name });
    await expect(seat).toContainText(count);
    expect(
      await seat
        .getByText(name, { exact: true })
        .evaluate((node) => node.scrollWidth <= node.clientWidth),
    ).toBe(true);
  }
  await changes(page).evaluate((node) =>
    node.scrollIntoView({ block: "center" }),
  );
  await capture(page, "members-seats-compact");
});

test("a former member's seat says so and its changes stay reviewable", async ({
  page,
}) => {
  const former = "f0e1a2b3-0000-4000-8000-00000000000f";
  const formerCursor = "c0ffee05-0000-4000-8000-000000000005";
  const scene = revertScene();
  scene.connections.one?.push({
    connectionId: formerCursor,
    authorId: former,
    revoked: true,
    client: "Cursor",
  });
  scene.changes[`one/${formerCursor}`] = manyChanges(1);
  await settingsPage(page, "Members", scene);
  const seat = changes(page)
    .getByRole("listitem")
    .filter({ hasText: "Former member" });
  await expect(seat).toContainText("1 connection · ID f0e1a2b3");
  await changes(page).evaluate((node) =>
    node.scrollIntoView({ block: "center" }),
  );
  await capture(page, "members-former");
  await seat.getByRole("button", { name: "Revert changes…" }).click();
  const dialog = review(page);
  await expect(dialog).toContainText("Former member · Orka");
  await expect(dialog.getByRole("status")).toHaveText(
    "1 change can be reverted · 0 skipped",
  );
});

test("project settings say when the connection check is slow", async ({
  page,
}) => {
  await page.clock.install();
  await settingsPage(page, "Members", revertScene({ pending: "list" }));
  const slow = changes(page).getByText(
    "Still checking cloud connections. You can use the other settings.",
  );
  await expect(changes(page)).toBeVisible();
  await expect(slow).toHaveCount(0);
  await page.clock.runFor(8_000);
  await expect(slow).toBeVisible();
});

test("a seat review tells apart connections with the same name", async ({
  page,
}) => {
  const second = "c0ffee06-0000-4000-8000-000000000006";
  const scene = revertScene();
  scene.connections.one?.push({
    connectionId: second,
    authorId: "owner",
    revoked: false,
    client: "Cursor",
  });
  scene.changes[`one/${second}`] = manyChanges(1);
  await settingsPage(page, "Members", scene);
  await changes(page)
    .getByRole("listitem")
    .filter({ hasText: "Morgan Taylor" })
    .getByRole("button", { name: "Revert changes…" })
    .click();
  const rows = review(page)
    .getByRole("list", { name: "Changes to revert" })
    .getByRole("listitem");
  await expect(rows.filter({ hasText: "Imported memory 1" })).toContainText(
    "Memory · Restore revision 2 · Cursor · ID c0ffee06",
  );
  await expect(rows.filter({ hasText: "Onboarding plan" })).toContainText(
    `Plan · Remove the created item · Cursor · ID ${cursor.slice(0, 8)}`,
  );
  await expect(rows.filter({ hasText: "Session summary" })).toContainText(
    "Session · Restore revision 2 · Claude",
  );
  await expect(rows.filter({ hasText: "Session summary" })).not.toContainText(
    "ID",
  );
});

test("a Member reverts only their own connection's changes", async ({
  page,
}) => {
  const settings = await settingsPage(page, "Members", revertScene(), {
    role: "member",
  });
  await expect(settings.getByText("Jamie Rivera").first()).toBeVisible();
  await settle(page);
  await expect(changes(page)).toHaveCount(0);
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const rows = changes(page).getByRole("listitem");
  await expect(rows).toHaveCount(1);
  await expect(rows.first()).toContainText("CursorOrka");
  await rows.first().getByRole("button", { name: "Revert changes…" }).click();
  await expect(review(page).getByRole("status")).toHaveText(
    "2 changes can be reverted · 0 skipped",
  );
  expect(
    (await revertRequests(page))
      .filter((request) => request.action === "preview")
      .map((request) => request.connectionId),
  ).toEqual([jamieCursor]);
});

test("connection changes say when there are none, and when the check failed", async ({
  page,
}) => {
  await settingsPage(
    page,
    "Connections",
    revertScene({ connections: {}, listError: "Service unavailable" }),
  );
  const section = changes(page);
  const alert = section.getByRole("alert");
  await expect(alert).toHaveText(
    "Couldn’t check cloud connections: Service unavailable. Retry",
  );
  await alert.scrollIntoViewIfNeeded();
  await capture(page, "connections-failed");
  await page.evaluate(() => {
    (window as any).connectionReverts.controls.listError = "";
  });
  await alert.getByRole("button", { name: "Retry" }).click();
  await expect(section).toContainText(
    "No cloud connections changed Team items in your projects.",
  );
});

test("connection changes show a skeleton while they load", async ({ page }) => {
  await settingsPage(page, "Connections", revertScene({ pending: "list" }));
  const region = changes(page).locator(".loading-region");
  await expect(region).toHaveAttribute("aria-busy", "true");
  await expect(page.getByText("Checking cloud connections…")).toBeAttached();
});

test("a deleted connection's changes stay revertible, and a review of only skips can't revert", async ({
  page,
}) => {
  await settingsPage(
    page,
    "Connections",
    revertScene({ previewError: "503: Service unavailable" }),
  );
  await reviewRow(page, "Connection").click();
  const dialog = review(page);
  const alert = dialog.getByRole("alert");
  await expect(alert).toHaveText(
    "Couldn’t check the changes: Service unavailable. Try again",
  );
  await expect(
    dialog.getByRole("button", { name: "Revert changes…" }),
  ).toBeDisabled();
  await alert.getByRole("button", { name: "Try again" }).click();
  // The button goes away while the preview loads, so focus stays on the step.
  await expect(
    dialog.getByRole("heading", { name: "Preview changes" }),
  ).toBeFocused();
  await expect(dialog.getByRole("status")).toHaveText(
    "1 change can be reverted · 1 skipped",
  );
  await expect(
    dialog.getByRole("list", {
      name: "The earlier version is unavailable · 1",
    }),
  ).toHaveText("Archived planPlan");
  await dialog.getByRole("button", { name: "Revert 1 change…" }).click();
  await dialog
    .getByRole("button", { name: "Revert 1 change", exact: true })
    .click();
  await expect(dialog.getByRole("status")).toHaveText("1 reverted · 0 skipped");
  expect(await applied(page)).toMatchObject([
    { connectionId: deleted, items: [{ resourceId: resourceId(9) }] },
  ]);

  await dialog.getByRole("button", { name: "Done" }).click();
  await reviewRow(page, "Connection").click();
  await expect(review(page).getByRole("status")).toHaveText(
    "0 changes can be reverted · 2 skipped",
  );
  await expect(
    review(page).getByRole("button", { name: "Revert changes…" }),
  ).toBeDisabled();
});

test("the revert flow works from the keyboard and keeps focus while busy", async ({
  page,
}) => {
  await settingsPage(page, "Connections", revertScene({ applyDelay: 1500 }));
  const opener = reviewRow(page, "Orka, Website");
  await opener.focus();
  await page.keyboard.press("Enter");
  const dialog = review(page);
  const cancel = dialog.getByRole("button", { name: "Cancel" });
  await expect(cancel).toBeFocused();
  await expect(dialog.getByRole("status")).toHaveText(
    "5 changes can be reverted · 2 skipped",
  );
  // The last change in the list comes just before the footer.
  await page.keyboard.press("Shift+Tab");
  const last = dialog.getByRole("checkbox", { name: /Website copy/ });
  await expect(last).toBeFocused();
  await page.keyboard.press("Space");
  await expect(last).not.toBeChecked();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Tab");
  const next = dialog.getByRole("button", { name: "Revert 4 changes…" });
  await expect(next).toBeFocused();
  await page.keyboard.press("Enter");
  const heading = dialog.getByRole("heading", { name: "Confirm revert" });
  await expect(heading).toBeFocused();
  // A second Enter doesn't confirm by accident.
  await page.keyboard.press("Enter");
  await expect(heading).toBeVisible();
  expect(await applied(page)).toEqual([]);
  await page.keyboard.press("Tab");
  await expect(
    dialog.getByRole("button", { name: "Back", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Tab");
  await page.keyboard.press("Enter");
  await expect(
    dialog.getByRole("button", { name: "Reverting changes…" }),
  ).toBeDisabled();
  await expect(heading).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toBeVisible();
  await expect(
    dialog.getByRole("heading", { name: "Revert results" }),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(opener).toBeFocused();
});

test("the review fits the smallest window and truncates long titles", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await settingsPage(page, "Connections", revertScene());
  await reviewRow(page, "Orka, Website").click();
  const dialog = review(page);
  await expect(dialog.getByRole("status")).toBeVisible();
  const box = (await dialog.boundingBox())!;
  expect(box.y + box.height).toBeLessThanOrEqual(640);
  expect(box.x + box.width).toBeLessThanOrEqual(900);
  const list = dialog.getByRole("list", { name: "Changes to revert" });
  expect(
    await list.evaluate((node) => node.scrollWidth <= node.clientWidth),
  ).toBe(true);
  await capture(page, "dialog-compact");
});
