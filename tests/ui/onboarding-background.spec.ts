import { AxeBuilder } from "@axe-core/playwright";
import {
  drawnAt,
  onboardingCalls,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const team = "Always have the latest from your team?";
const solo = "Always have the latest in every agent?";
const modal = (page: Page, name = team) => page.getByRole("dialog", { name });
const step = (page: Page) =>
  page
    .getByRole("region", { name: "Finish setting up Thencee" })
    .locator('[data-step="background"]');
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const usage = async (page: Page) =>
  (await onboardingCalls(page, "record_desktop_usage")).flatMap(
    (args) => args.events as string[],
  );

async function open(
  page: Page,
  options: SignedOutOptions = {},
  draft: Record<string, unknown> = {},
) {
  await page.clock.setFixedTime(drawnAt);
  await signedOut(page, {
    plugins: { claude: "installed", codex: "installed" },
    ...options,
    home: { draft },
  });
}

test("the modal opens over Home once, keeps focus inside, and has no accessibility violations", async ({
  page,
}) => {
  await open(page);
  await expect(modal(page)).toBeVisible();
  await expect(modal(page)).toContainText(
    "Syncs even when the window is closed",
  );
  await expect(modal(page)).toContainText(
    "Shared updates sync without opening Thencee",
  );
  await expect(modal(page)).toContainText(
    "See status and pause from the menu bar",
  );
  await expect
    .poll(() => actions(page, "adjust"))
    .toEqual([{ backgroundAsked: true }]);
  for (let index = 0; index < 4; index += 1) {
    await page.keyboard.press("Tab");
    expect(
      await modal(page).evaluate((node) =>
        node.contains(document.activeElement),
      ),
    ).toBe(true);
  }
  expect(
    (
      await new AxeBuilder({ page })
        .include('[role="dialog"]')
        .exclude(".ob-background__visual")
        .analyze()
    ).violations,
  ).toEqual([]);
});

test("Not now and Escape close it and leave the step open, and it is not asked again", async ({
  page,
}) => {
  await open(page);
  await modal(page).getByRole("button", { name: "Not now" }).click();
  await expect(modal(page)).toHaveCount(0);
  await expect(step(page).getByRole("button")).toHaveText("Turn on");
  await step(page).getByRole("button", { name: "Turn on" }).click();
  await expect(modal(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(modal(page)).toHaveCount(0);
  await expect(
    step(page).getByRole("button", { name: "Turn on" }),
  ).toBeFocused();
  await page.getByRole("button", { name: /^View Skills/ }).click();
  await page.getByRole("button", { name: "Home", exact: true }).click();
  await expect(step(page)).toBeVisible();
  await expect(modal(page)).toHaveCount(0);
  expect(await actions(page, "adjust")).toEqual([{ backgroundAsked: true }]);
  expect(await actions(page, "background")).toEqual([]);
});

test("Turn on shows Turning on with both buttons disabled, and Escape cannot close it meanwhile", async ({
  page,
}) => {
  await open(page, { background: "pending" });
  await modal(page).getByRole("button", { name: "Turn on" }).click();
  await expect(
    modal(page).getByRole("button", { name: "Turning on…" }),
  ).toBeDisabled();
  await expect(
    modal(page).getByRole("button", { name: "Not now" }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(modal(page)).toBeVisible();
});

test("once it turns on the modal closes, a toast says so, and the step is done", async ({
  page,
}) => {
  await open(page, { background: "on" });
  await modal(page).getByRole("button", { name: "Turn on" }).click();
  await expect(modal(page)).toHaveCount(0);
  await expect(page.locator(".ob-home-toast")).toHaveText(
    "Background sync is on.",
  );
  await expect(step(page).getByRole("img")).toHaveAccessibleName("Done");
  await expect(step(page).getByRole("button")).toHaveText("View");
  await expect(
    page
      .getByRole("region", { name: "Finish setting up Thencee" })
      .locator(".ob-home__progress"),
  ).toHaveText("2 of 6");
});

test("when macOS has the login item off it asks to allow Thencee in System Settings, then turns on after coming back", async ({
  page,
}) => {
  await open(page, { background: "login-item" });
  await modal(page).getByRole("button", { name: "Turn on" }).click();
  const allow = modal(page, "Allow Thencee in System Settings");
  await expect(allow).toBeVisible();
  for (const line of [
    "Open Login Items & Extensions",
    "Turn on Thencee under Allow in the Background",
    "Return here and sync starts",
  ])
    await expect(allow).toContainText(line);
  await expect(
    allow.getByRole("button", { name: "Open System Settings" }),
  ).toBeFocused();
  expect(
    (
      await new AxeBuilder({ page })
        .include('[role="dialog"]')
        .exclude(".ob-background__visual")
        .analyze()
    ).violations,
  ).toEqual([]);
  await allow.getByRole("button", { name: "Open System Settings" }).click();
  expect(await actions(page, "open-settings")).toEqual([{ kind: "login" }]);
  await setOnboarding(page, { background: "on" });
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await expect(allow).toHaveCount(0);
  await expect(page.locator(".ob-home-toast")).toHaveText(
    "Background sync is on.",
  );
  expect(await actions(page, "background")).toHaveLength(2);
});

test("a failure keeps the modal open with a toast that tries again", async ({
  page,
}) => {
  await open(page, { background: "fail" });
  await modal(page).getByRole("button", { name: "Turn on" }).click();
  const toast = modal(page).getByRole("alert");
  await expect(toast).toContainText("Couldn’t turn on background sync.");
  await expect(
    modal(page).getByRole("button", { name: "Turn on" }),
  ).toBeEnabled();
  await setOnboarding(page, { background: "on" });
  await toast.getByRole("button", { name: "Try again" }).click();
  await expect(modal(page)).toHaveCount(0);
  await expect(page.locator(".ob-home-toast")).toHaveText(
    "Background sync is on.",
  );
});

test("someone using Thencee just for themselves gets the solo wording", async ({
  page,
}) => {
  await open(page, {}, { setup: "solo" });
  await expect(modal(page, solo)).toBeVisible();
  await expect(modal(page, solo)).toContainText(
    "Every agent gets your latest work",
  );
  await expect(modal(page, solo)).not.toContainText("Shared updates");
});

test("it is not shown when background sync is already on", async ({ page }) => {
  await page.clock.setFixedTime(drawnAt);
  await signedOut(page, { home: { background: true } });
  await expect(
    page.getByRole("region", { name: "Finish setting up Thencee" }),
  ).toBeVisible();
  await expect(modal(page)).toHaveCount(0);
});

test("the modal records its buttons and toasts without names", async ({
  page,
}) => {
  await open(page, { background: "fail" });
  await modal(page).getByRole("button", { name: "Turn on" }).click();
  await expect(modal(page).getByRole("alert")).toBeVisible();
  await modal(page).getByRole("button", { name: "Not now" }).click();
  await expect
    .poll(async () =>
      (await usage(page)).filter((event) => event.includes("background_sync")),
    )
    .toEqual([
      "onboarding_step_shown:background_sync",
      "onboarding_control_used:background_sync:background_on:none",
      "onboarding_toast_shown:background_sync:background_on",
      "onboarding_control_used:background_sync:background_not_now:none",
      "onboarding_step_skipped:background_sync:under_10s",
    ]);
});
