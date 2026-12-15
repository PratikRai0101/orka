import { fileURLToPath } from "node:url";
import { test, expect, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";

async function fixture(page: Page) {
  await page.clock.install();
  await page.route("**/toast-fixture", (route) =>
    route.fulfill({
      contentType: "text/html",
      body: `<!doctype html><html lang="en"><head><title>Orka toast preview</title></head><body><div id="root"></div><script type="module" src="/@fs/${fileURLToPath(new URL("./fixtures/toasts.ts", import.meta.url))}"></script></body></html>`,
    }),
  );
  await page.goto("/toast-fixture");
  await expect(
    page.getByRole("button", { name: "Show info", exact: true }),
  ).toBeVisible();
}
const toast = (page: Page) => page.locator("[data-orka-toast]");
const fill = (page: Page) =>
  page
    .locator(".toast-timer")
    .evaluate((node) => node.getBoundingClientRect().width);

test("matches Figma, floats bottom-center, fills for five seconds, then dismisses", async ({
  page,
}) => {
  await fixture(page);
  const before = await page.getByRole("heading").boundingBox();
  await page.getByRole("button", { name: "Show info", exact: true }).click();
  await expect(toast(page)).toHaveText("Changes will save as a copyDismiss");
  await page.clock.runFor(2500);
  const box = (await toast(page).boundingBox())!;
  const main = (await page.locator("main").boundingBox())!;
  expect(box.width).toBe(440);
  expect(box.height).toBe(50);
  expect(
    Math.abs(box.x + box.width / 2 - main.x - main.width / 2),
  ).toBeLessThan(1);
  expect(main.y + main.height - box.y - box.height).toBe(24);
  expect(await page.getByRole("heading").boundingBox()).toEqual(before);
  await expect(toast(page)).toHaveCSS("border-radius", "16px");
  await expect(toast(page)).toHaveCSS("background-color", "rgb(28, 28, 28)");
  await expect(page.locator(".toast-timer")).toHaveCSS(
    "background-color",
    "rgba(255, 255, 255, 0.1)",
  );
  expect(await fill(page)).toBeGreaterThan(35);
  expect(await fill(page)).toBeLessThan(45);
  await page.screenshot({ path: "artifacts/toasts/timer-halfway.png" });
  await page.clock.runFor(2800);
  await expect(toast(page)).toHaveCount(0);
});

test("hover and keyboard focus pause the remaining time; Escape restores focus", async ({
  page,
}) => {
  await fixture(page);
  const origin = page.getByRole("button", { name: "Show info", exact: true });
  await origin.click();
  await page.clock.runFor(1000);
  await toast(page).hover();
  const paused = await fill(page);
  await page.clock.runFor(6000);
  await expect(toast(page)).toBeVisible();
  expect(Math.abs((await fill(page)) - paused)).toBeLessThan(1);
  await page.mouse.move(2, 2);
  await page.clock.runFor(1000);
  await page.keyboard.press("Alt+t");
  await expect(toast(page).getByRole("button")).toBeFocused();
  await page.clock.runFor(6000);
  await expect(toast(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await page.clock.runFor(400);
  await expect(toast(page)).toHaveCount(0);
  await expect(origin).toBeFocused();
});

test("queue is deduplicated and only the front toast uses its five-second window", async ({
  page,
}) => {
  await fixture(page);
  const show = page.getByRole("button", { name: "Show info", exact: true });
  await show.click();
  await show.click();
  await page.clock.runFor(3000);
  await page.getByRole("button", { name: "Queue next", exact: true }).click();
  await expect(page.locator(".toast-queued")).toHaveCount(1);
  await page.clock.runFor(2300);
  await expect(toast(page)).toContainText("Sync requested");
  expect(await fill(page)).toBeLessThan(10);
  await page.clock.runFor(5400);
  await expect(toast(page)).toHaveCount(0);
});

test("pointer dismissal returns focus to the control that showed the toast", async ({
  page,
}) => {
  await fixture(page);
  await page.getByRole("button", { name: "Queue next", exact: true }).focus();
  const origin = page.getByRole("button", { name: "Show info", exact: true });
  await origin.click();
  await toast(page).getByRole("button", { name: "Dismiss" }).click();
  await page.clock.runFor(400);
  await expect(toast(page)).toHaveCount(0);
  await expect(origin).toBeFocused();
});

for (const dismissal of ["timeout", "Escape"] as const) {
  test(`${dismissal} outside the toast preserves focus on another control`, async ({
    page,
  }) => {
    await fixture(page);
    await page.getByRole("button", { name: "Show info", exact: true }).click();
    const next = page.getByRole("button", { name: "Queue next", exact: true });
    await next.focus();
    await page.mouse.move(2, 2);
    if (dismissal === "Escape") await page.keyboard.press("Escape");
    await page.clock.runFor(dismissal === "timeout" ? 5500 : 400);
    await expect(toast(page)).toHaveCount(0);
    await expect(next).toBeFocused();
  });
}

test("a deferred toast returns to the control chosen before it appeared", async ({
  page,
}) => {
  await fixture(page);
  await page
    .getByRole("button", { name: "Deferred toast", exact: true })
    .click();
  const next = page.getByRole("button", { name: "Queue next", exact: true });
  await next.focus();
  await page.clock.runFor(1200);
  await expect(toast(page)).toBeVisible();
  await page.keyboard.press("Alt+t");
  await expect(toast(page).getByRole("button")).toBeFocused();
  await page.keyboard.press("Escape");
  await page.clock.runFor(400);
  await expect(toast(page)).toHaveCount(0);
  await expect(next).toBeFocused();
});

test("timeouts never run actions; a click runs exactly once", async ({
  page,
}) => {
  await fixture(page);
  await page.getByRole("button", { name: "Show action", exact: true }).click();
  await page.clock.runFor(5400);
  await expect(page.getByLabel("Action count")).toHaveText("0");
  await page.getByRole("button", { name: "Show action", exact: true }).click();
  await toast(page).getByRole("button", { name: "Try again" }).dblclick();
  await expect(page.getByLabel("Action count")).toHaveText("1");
});

test("project changes clear feedback and reject an old asynchronous completion", async ({
  page,
}) => {
  await fixture(page);
  await page.getByRole("button", { name: "Show info", exact: true }).click();
  await page
    .getByRole("button", { name: "Deferred toast", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Change project", exact: true })
    .click();
  await page.clock.runFor(1400);
  await expect(toast(page)).toHaveCount(0);
  await page
    .getByRole("button", { name: "Change project", exact: true })
    .click();
  await page.clock.runFor(400);
  await expect(toast(page)).toHaveCount(0);
});

test("modal toast remains at the workspace bottom and supports focus and dismissal", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await fixture(page);
  await page.getByRole("button", { name: "Open dialog", exact: true }).click();
  await page.clock.runFor(300);
  const dialog = page.getByRole("dialog");
  await dialog.getByRole("button", { name: "Save test preference" }).click();
  await expect(dialog.getByRole("status")).toHaveText("Sharing choices saved");
  await page.clock.runFor(300);
  const box = (await toast(page).boundingBox())!;
  const main = (await page.locator("main").boundingBox())!;
  expect(main.y + main.height - box.y - box.height).toBe(24);
  expect(box.x + box.width / 2).toBe(main.x + main.width / 2);
  await page.keyboard.press("Alt+t");
  await expect(toast(page).getByRole("button")).toBeFocused();
  await page.keyboard.press("Escape");
  await page.clock.runFor(400);
  await expect(toast(page)).toHaveCount(0);
  await expect(dialog).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Save test preference" }),
  ).toBeFocused();
});

test("a showing toast keeps its place while a dialog grows in, then moves into the dialog", async ({
  page,
}) => {
  type Sample = { centre: number; bottom: number; entering: boolean };
  await page.emulateMedia({ reducedMotion: "no-preference" });
  await fixture(page);
  await page.getByRole("button", { name: "Show info", exact: true }).click();
  await expect(toast(page)).toBeVisible();
  // The toast's resting place: centred in the workspace, 24px above its bottom.
  const main = (await page.locator("main").boundingBox())!;
  const centre = main.x + main.width / 2;
  const bottom = main.y + main.height - 24;
  await page.evaluate(() => {
    const samples: Sample[] = [];
    (window as unknown as { samples: Sample[] }).samples = samples;
    // Samples the toast every frame from the dialog's first frame until its entry has finished.
    new MutationObserver((_, observer) => {
      const dialog = document.querySelector('[role="dialog"]');
      if (!dialog) return;
      observer.disconnect();
      const sample = () => {
        const box = document
          .querySelector("[data-orka-toast]")
          ?.getBoundingClientRect();
        const entering = dialog.getAnimations().length > 0;
        samples.push({
          centre: box ? box.x + box.width / 2 : Number.NaN,
          bottom: box?.bottom ?? Number.NaN,
          entering,
        });
        if (entering || samples.length < 3) requestAnimationFrame(sample);
      };
      sample();
    }).observe(document.body, { childList: true, subtree: true });
  });
  await page.getByRole("button", { name: "Open dialog", exact: true }).click();
  const dialog = page.getByRole("dialog", { name: "Toast review" });
  await expect(dialog.getByRole("status")).toHaveText(
    "Changes will save as a copy",
  );
  const samples = await page.evaluate(
    () => (window as unknown as { samples: Sample[] }).samples,
  );
  expect(samples.some(({ entering }) => entering)).toBe(true);
  for (const sample of samples) {
    expect(Math.abs(sample.centre - centre)).toBeLessThan(1);
    // The toast's own entry starts 4px low, both when it appears and when it moves into the dialog.
    expect(sample.bottom - bottom).toBeGreaterThan(-1);
    expect(sample.bottom - bottom).toBeLessThan(5);
  }
  await expect
    .poll(async () => {
      const box = (await toast(page).boundingBox())!;
      return box.y + box.height;
    })
    .toBeCloseTo(bottom, 0);
});

test("inactive app pauses the timer; compact reduced-motion feedback remains accessible", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.setViewportSize({ width: 900, height: 640 });
  await fixture(page);
  await page.getByRole("button", { name: "Show info", exact: true }).click();
  await page.clock.runFor(1000);
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  await page.clock.runFor(6000);
  await expect(toast(page)).toBeVisible();
  const results = await new AxeBuilder({ page })
    .include(".orka-toast")
    .analyze();
  expect(results.violations).toEqual([]);
  await page.screenshot({
    path: "artifacts/toasts/compact-reduced-motion.png",
  });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.clock.runFor(4500);
  await expect(toast(page)).toHaveCount(0);
});
