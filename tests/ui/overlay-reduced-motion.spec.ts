import { test, expect, type Locator } from "./support/test.js";
import { resourceLibraryFixture } from "./fixtures/resource-library.js";

async function expectStill(overlay: Locator) {
  await expect(overlay).toBeVisible();
  await expect(overlay).toHaveCSS("animation-name", "none");
  await expect(overlay).toHaveCSS("transition-duration", "0s");
  expect(
    await overlay.evaluate(
      (element) => element.getAnimations({ subtree: true }).length,
    ),
  ).toBe(0);
}

test("reduced motion stills context menus, action popovers and dialogs", async ({
  page,
}) => {
  await resourceLibraryFixture(page, { piSession: true });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.evaluate(() => {
    const started: string[] = [];
    (window as unknown as { motionStarts: string[] }).motionStarts = started;
    document.addEventListener("animationstart", (event) =>
      started.push(`animation ${event.animationName}`),
    );
    document.addEventListener("transitionrun", (event) =>
      started.push(`transition ${event.propertyName}`),
    );
  });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("table")
    .locator("tbody tr")
    .filter({
      has: page.getByRole("button", {
        name: "Private Pi session",
        exact: true,
      }),
    })
    .click({ button: "right", position: { x: 8, y: 8 } });
  const menu = page.getByRole("menu");
  await expectStill(menu);
  await menu.getByRole("menuitem").first().hover();
  const launch = menu.getByRole("menuitem", {
    name: "Continue or fork in…",
    exact: true,
  });
  await launch.hover();
  await launch.click();
  await expect(menu).toHaveCount(0);

  const dialog = page.getByRole("dialog", {
    name: "Continue or fork session",
    exact: true,
  });
  await expectStill(dialog);
  const choose = dialog.getByRole("button", {
    name: "Choose how to open session",
    exact: true,
  });
  await choose.click();
  const popover = page.getByRole("dialog", {
    name: "Open session",
    exact: true,
  });
  await expectStill(popover);
  await page.keyboard.press("Escape");
  await expect(popover).toHaveCount(0);
  await expect(choose).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);

  expect(
    await page.evaluate(
      () => (window as unknown as { motionStarts: string[] }).motionStarts,
    ),
  ).toEqual([]);
});
