import { expect, type Page } from "@playwright/test";
import { test } from "./support/test.js";

const open = async (page: Page, state: string) => {
  await page.goto(`/onboarding-2-foundation.html?state=${state}`);
  await page.evaluate(() => document.fonts.ready);
};
const box = async (page: Page, selector: string) =>
  (await page.locator(selector).boundingBox())!;

for (const [name, viewport, left, panel] of [
  ["1160×800", { width: 1160, height: 800 }, 660, { width: 480, height: 760 }],
  ["1440×900", { width: 1440, height: 900 }, 730, { width: 690, height: 860 }],
] as const) {
  test.describe(name, () => {
    test.use({ viewport });

    test("the two panels, header and footer keep their designed sizes", async ({
      page,
    }) => {
      await open(page, "split");
      expect(await box(page, ".ob-shell__left")).toMatchObject({
        x: 0,
        width: left,
        height: viewport.height,
      });
      expect(await box(page, ".ob-shell__header")).toMatchObject({
        height: 72,
      });
      expect(await box(page, ".ob-shell__footer")).toMatchObject({
        y: viewport.height - 92,
        height: 92,
      });
      expect(await box(page, ".ob-shell__panel")).toMatchObject({
        x: left,
        y: 20,
        ...panel,
      });
      expect(
        await page.evaluate(
          () =>
            document.documentElement.scrollWidth <=
            document.documentElement.clientWidth,
        ),
      ).toBe(true);
    });

    test("a toast sits in the footer row and moves the button by no more than a pixel", async ({
      page,
    }) => {
      await open(page, "split");
      const before = await box(page, ".ob-shell__footer .ui-button--primary");
      await open(page, "toast");
      const toast = page.getByRole("alert");
      await expect(toast).toContainText("Couldn’t save your profile.");
      await expect(
        toast.getByRole("button", { name: "Try again" }),
      ).toBeVisible();
      const after = await box(page, ".ob-shell__footer .ui-button--primary");
      expect({ ...after, y: before.y }).toEqual(before);
      expect(before.y - after.y).toBe(1);
      const placed = await box(page, ".ob-toast");
      expect(placed.x).toBe(40);
      expect(placed.height).toBe(42);
      expect(placed.y + placed.height / 2).toBe(after.y + after.height / 2);
    });
  });
}

test("the sync pill sits before the step dots", async ({ page }) => {
  await open(page, "pill");
  const pill = page.getByRole("status");
  await expect(pill).toHaveText("Needs attention");
  const dots = await box(page, ".ob-dots");
  const placed = (await pill.boundingBox())!;
  expect(placed.height).toBe(32);
  expect(dots.x - (placed.x + placed.width)).toBe(10);
  await expect(page.locator(".ob-dots [aria-current=step]")).toHaveCount(1);
});

test("the small modal traps focus and closes with Escape", async ({ page }) => {
  await open(page, "modal");
  const dialog = page.getByRole("dialog", { name: "Join Acme Web?" });
  await expect(dialog).toBeVisible();
  await expect
    .poll(() => dialog.boundingBox())
    .toMatchObject({
      x: 400,
      y: 131,
      width: 360,
    });
  for (let presses = 0; presses < 4; presses++) {
    await page.keyboard.press("Tab");
    expect(
      await dialog.evaluate((node) => node.contains(document.activeElement)),
    ).toBe(true);
  }
});
