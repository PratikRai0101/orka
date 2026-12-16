import { test, expect, type Page } from "./support/test.js";
import { settingsFixture, settingsCalls } from "./fixtures/settings.js";

const analyticsSwitch = (page: Page) =>
  page.getByRole("switch", { name: "Share usage analytics", exact: true });
const preferenceWrites = async (page: Page) =>
  (await settingsCalls(page))
    .filter(
      (call) =>
        call.command === "settings_command" &&
        call.args.action === "set-analytics-preference",
    )
    .map((call) => call.args.input);
const usageSignals = async (page: Page): Promise<string[]> =>
  (await settingsCalls(page))
    .filter((call) => call.command === "record_desktop_usage")
    .flatMap((call) => call.args.events);

async function openProfile(page: Page, options = {}) {
  const settings = await settingsFixture(page, options);
  await settings.getByRole("button", { name: "Profile", exact: true }).click();
  await expect(
    settings.getByRole("textbox", { name: "Display name" }),
  ).toBeVisible();
  return settings;
}

test("an API without account preferences hides the analytics toggle without an error", async ({
  page,
}) => {
  const settings = await openProfile(page);
  await expect(analyticsSwitch(page)).toHaveCount(0);
  await expect(settings.getByText("Share usage analytics")).toHaveCount(0);
  await expect(settings.getByRole("alert")).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args?.action === "analytics-preference",
    ),
  ).toEqual([]);
});

test("the analytics toggle saves the account choice and opting out sends no event", async ({
  page,
}) => {
  const settings = await openProfile(page, { accountPreferences: true });
  const toggle = analyticsSwitch(page);
  await expect(toggle).toBeChecked();
  await expect(
    settings.getByText(
      "Sends events about which Thencee features you use, linked to your account. Operational counts stay in Thencee’s own database either way.",
    ),
  ).toBeVisible();
  await expect
    .poll(() => usageSignals(page))
    .toContain("settings_section_viewed:account");
  const before = await usageSignals(page);

  await toggle.click();
  await expect(toggle).not.toBeChecked();
  expect(await preferenceWrites(page)).toEqual([{ analyticsOptOut: true }]);
  await page.waitForTimeout(2_000);
  expect(await usageSignals(page)).toEqual(before);

  await toggle.click();
  await expect(toggle).toBeChecked();
  expect(await preferenceWrites(page)).toEqual([
    { analyticsOptOut: true },
    { analyticsOptOut: false },
  ]);
});

test("the analytics toggle shows a saved opt-out and keeps it when a save fails", async ({
  page,
}) => {
  const settings = await openProfile(page, {
    accountPreferences: true,
    analyticsOptOut: true,
    failAnalyticsSave: true,
  });
  const toggle = analyticsSwitch(page);
  await expect(toggle).not.toBeChecked();
  await toggle.click();
  await expect(settings.getByRole("alert")).toContainText(
    "Couldn’t save the analytics setting.",
  );
  await expect(toggle).not.toBeChecked();
  await expect(toggle).toBeEnabled();

  await settings
    .getByRole("button", { name: "Try again", exact: true })
    .click();
  await expect(settings.getByRole("alert")).toHaveCount(0);
  await expect(toggle).not.toBeChecked();
});
