import { test, expect, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import { syncAttentionFixture } from "./fixtures/sync-attention.js";

const chip = (page: Page) => page.locator(".workspace-header .sync-status");
const panel = (page: Page) =>
  page.getByRole("dialog", { name: "Sync status and notifications" });

async function openPanel(page: Page, receipts?: "recent" | "empty") {
  await syncAttentionFixture(page, { receipts });
  await page.goto("/");
  await expect(chip(page)).toHaveAttribute("aria-label", "Needs you, 4 items");
  await chip(page).click();
  await expect(panel(page)).toBeVisible();
  return panel(page);
}

test("Recent says what became of the latest uploads, and the keyboard opens a choice", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  const dialog = await openPanel(page, "recent");
  const needsYou = dialog.getByRole("tab", { name: /Needs you/ });
  await expect(needsYou).toHaveAttribute("aria-selected", "true");
  await expect(dialog.getByRole("tab")).toHaveText([
    "Needs you4",
    "Up next1",
    "Recent",
  ]);
  await needsYou.focus();
  await page.keyboard.press("End");
  const recent = dialog.getByRole("tab", { name: "Recent" });
  await expect(recent).toBeFocused();
  await expect(recent).toHaveAttribute("aria-selected", "true");

  const list = dialog.getByRole("list", { name: "Recent uploads" });
  const rows = list.getByRole("listitem");
  await expect(rows).toHaveCount(15);
  await expect(rows.locator(".sync-needs-copy span")).toHaveText(
    [
      "Needs your choice",
      "Needs your choice",
      "Merged with a teammate’s edit",
      "Waiting on team",
      "Kept",
      "Kept",
      "Memory edit saved separately",
      "Refused: contains a secret",
      "Rejected in review",
      "Changed during review",
      "Another version kept",
      "Already up to date",
      "Upload failed after retries",
      "Couldn’t merge with a teammate’s edit",
      "Conflicted with the team copy",
    ].map((status) => new RegExp(`^${status} · \\d+[mhd] ago$`)),
  );
  const decided = rows.first().locator("time");
  await expect(decided).toHaveText("2m ago");
  await expect(decided).toHaveAttribute("title", /^Decided /);
  await expect(rows.nth(4).locator("strong")).toHaveText(
    "Docs · Docs migration",
  );
  // A long name keeps to one line and shows in full on hover.
  const handbook = rows.nth(3).locator("strong");
  await expect(handbook).toHaveAttribute(
    "title",
    "Onboarding handbook for contributors joining the desktop, service and documentation teams",
  );
  expect(
    await handbook.evaluate((node) => node.scrollWidth > node.clientWidth),
  ).toBe(true);
  // Only the two choices act.
  await expect(list.getByRole("button")).toHaveText(["Review", "Resolve"]);
  const tabPanel = dialog.getByRole("tabpanel");
  await expect(tabPanel).toHaveAttribute("data-fade", "true");
  const box = await dialog.boundingBox();
  expect(box!.y + box!.height).toBeLessThanOrEqual(640);
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);

  await page.keyboard.press("Tab");
  await expect(tabPanel).toBeFocused();
  await page.keyboard.press("Tab");
  const review = list.getByRole("button", { name: "Review Writing guide" });
  await expect(review).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("dialog", { name: "Review local update" }),
  ).toBeVisible();
});

test("only a row with a button lights up under the pointer", async ({
  page,
}) => {
  const dialog = await openPanel(page, "recent");
  await dialog.getByRole("tab", { name: "Recent" }).click();
  const rows = dialog
    .getByRole("list", { name: "Recent uploads" })
    .getByRole("listitem");
  const background = (index: number) =>
    rows.nth(index).evaluate((row) => getComputedStyle(row).backgroundColor);
  await rows.nth(2).hover();
  expect(await background(2)).toBe("rgba(0, 0, 0, 0)");
  await rows.nth(0).hover();
  expect(await background(0)).not.toBe("rgba(0, 0, 0, 0)");
});

test("Resolve on a held session opens its choice", async ({ page }) => {
  const dialog = await openPanel(page, "recent");
  await dialog.getByRole("tab", { name: "Recent" }).click();
  await dialog
    .getByRole("button", { name: "Resolve Implementation session" })
    .click();
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByText("Two session versions need a choice."),
  ).toBeVisible();
});

for (const [width, height] of [
  [1160, 800],
  [900, 640],
])
  test(`Recent keeps its place with the sidebar collapsed at ${width}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    await page.emulateMedia({ reducedMotion: "reduce" });
    const dialog = await openPanel(page, "recent");
    const showRecent = async () => {
      await dialog.getByRole("tab", { name: "Recent" }).click();
      const list = dialog.getByRole("list", { name: "Recent uploads" });
      await expect(list.getByRole("listitem")).toHaveCount(15);
      return {
        box: await dialog.boundingBox(),
        overflow: await list.evaluate(
          (node) => node.scrollWidth - node.clientWidth,
        ),
      };
    };
    const expanded = await showRecent();
    await page.keyboard.press("Escape");
    await page.getByRole("button", { name: "Collapse sidebar" }).click();
    await expect(page.locator(".sidebar")).toHaveClass(/sidebar-collapsed/);
    await chip(page).click();
    const collapsed = await showRecent();
    expect(collapsed).toEqual(expanded);
    expect(collapsed.overflow).toBe(0);
    expect(collapsed.box!.y + collapsed.box!.height).toBeLessThanOrEqual(
      height,
    );
  });

test("with nothing else listed, the menu rests on Recent and past choices have no button", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await syncAttentionFixture(page, { receipts: "idle" });
  await page.goto("/");
  await expect(chip(page)).toHaveAttribute("aria-label", "Up to date");
  await chip(page).click();
  const dialog = panel(page);
  await expect(dialog.getByRole("tab", { selected: true })).toHaveText(
    "Recent",
  );
  const rows = dialog
    .getByRole("list", { name: "Recent uploads" })
    .getByRole("listitem");
  await expect(rows).toHaveCount(15);
  await expect(rows.nth(0)).toHaveText(
    "Writing guideCouldn’t merge with a teammate’s edit · 2m ago",
  );
  await expect(rows.nth(1)).toHaveText(
    "Implementation sessionChanged elsewhere first · 6m ago",
  );
  await expect(dialog.getByRole("tabpanel").getByRole("button")).toHaveCount(0);
  const accessibility = await new AxeBuilder({ page })
    .include(".sync-menu")
    .analyze();
  expect(accessibility.violations).toEqual([]);
});

test("Recent is quiet before the first upload and absent without receipts", async ({
  page,
}) => {
  let dialog = await openPanel(page, "empty");
  await dialog.getByRole("tab", { name: "Recent" }).click();
  await expect(dialog.getByRole("tabpanel")).toHaveText("No recent uploads");
  await page.keyboard.press("Escape");
  await expect(chip(page)).toBeFocused();

  dialog = await openPanel(page);
  await expect(dialog.getByRole("tab")).toHaveText(["Needs you4", "Up next1"]);
});
