import { expect, test } from "@playwright/test";
import {
  firstTeam,
  inboxFixture,
  type InboxFixture,
} from "./fixtures/inbox.js";

test.beforeEach(async ({ page }) => {
  await page.clock.setFixedTime(new Date("2026-11-20T10:30:00Z"));
});

test("opens the account inbox at compact size and keeps it across projects", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page);
  await page.getByRole("button", { name: "Collapse sidebar" }).press("Enter");
  const inbox = page.getByRole("button", { name: "Inbox", exact: true });
  await inbox.press("Enter");
  await expect(inbox).toHaveAttribute("aria-current", "page");
  await expect(page.getByRole("heading", { name: "Inbox" })).toBeVisible();
  const messages = page.getByRole("list", { name: "Inbox messages" });
  await expect(
    messages.getByRole("button", {
      name: /Review the onboarding copy Team · Studio/,
    }),
  ).toBeVisible();
  await expect(
    messages.getByRole("button", {
      name: /Pick up the export investigation Private Cloud/,
    }),
  ).toBeVisible();

  await page.getByRole("combobox", { name: "Select project" }).click();
  await page.getByRole("option", { name: "Research" }).click();
  await expect(page.getByRole("heading", { name: "Inbox" })).toBeVisible();
  await expect(messages.getByRole("button")).toHaveCount(4);
  expect(
    await page
      .locator(".inbox-content")
      .evaluate((element) => element.scrollWidth <= element.clientWidth),
  ).toBe(true);
});

test("keeps an unbroken long message within the compact reader", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page);
  const body = "Unbroken".repeat(1000);
  await page.evaluate((text) => {
    const message = (window as unknown as InboxFixture).inboxState.items[0];
    message.title = "Title".repeat(32);
    message.projectName = "Project".repeat(26);
    message.preview = text.slice(0, 160);
    message.body = text;
  }, body);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /^TitleTitleTitle/ });
  await expect(row).toBeVisible();
  const fits = () =>
    page
      .locator(".inbox-content")
      .evaluate((canvas) => canvas.scrollWidth <= canvas.clientWidth);
  expect(await fits()).toBe(true);
  await row.click();
  await expect(page.locator(".inbox-reader-body")).toHaveText(body);
  expect(await fits()).toBe(true);
});

test("claims, releases, and completes a message using the latest revision", async ({
  page,
}) => {
  await inboxFixture(page);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /Review the onboarding copy/ });
  await row.click();
  await expect(
    page.getByRole("button", { name: "Back to Inbox" }),
  ).toBeFocused();
  await expect(page.getByText(/The new welcome screen is ready/)).toBeVisible();
  await page.getByRole("button", { name: "Claim message" }).click();
  await expect(page.getByText("Claimed by you")).toBeVisible();
  await page.getByRole("button", { name: "Release claim" }).click();
  await page.getByRole("button", { name: "Claim message" }).click();
  await page.getByRole("button", { name: "Mark complete" }).click();
  await expect(
    page.locator("article").getByText("Done", { exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Back to Inbox" }).click();
  await expect(row).toBeFocused();
  await page.getByRole("button", { name: "Open", exact: true }).click();
  await expect(row).toHaveCount(0);
  const revisions = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls
      .filter((call) => call.action === "update")
      .map((call) => call.input.expectedRevision),
  );
  expect(revisions).toEqual([1, 2, 3, 4]);
});

test("routes explicitly and retries an unconfirmed send without duplicating it", async ({
  page,
}) => {
  await inboxFixture(page, { failSendOnce: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page.getByRole("button", { name: "New message" }).click();
  const dialog = page.getByRole("dialog", { name: "New message" });
  await dialog
    .getByRole("textbox", { name: "Title" })
    .fill("Follow up on the pilot");
  await dialog
    .getByRole("textbox", { name: "Message" })
    .fill("Write a short summary for the next review.");
  const send = dialog.getByRole("button", { name: "Send message" });
  await expect(send).toBeDisabled();
  await dialog
    .getByRole("combobox", { name: "Destination" })
    .selectOption(firstTeam);
  await send.click();
  await expect(dialog.getByRole("alert")).toContainText(
    "Couldn’t confirm delivery",
  );
  await send.click();
  await expect(dialog).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: /Follow up on the pilot Team · Studio/ }),
  ).toHaveCount(1);
  const sends = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls.filter(
      (call) => call.action === "send",
    ),
  );
  expect(sends).toHaveLength(2);
  expect(sends[0]).toEqual(sends[1]);
  expect(sends[0]).toMatchObject({
    accountId: "account",
    serviceOrigin: "https://inbox.example.test",
    input: { projectId: firstTeam },
  });
});

test("reloads the winner of a competing claim", async ({ page }) => {
  await inboxFixture(page, { conflict: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /Review the onboarding copy/ })
    .click();
  await page.getByRole("button", { name: "Claim message" }).click();
  await expect(page.getByText("Claimed by Cameron Lee")).toBeVisible();
  await expect(page.getByRole("alert")).toContainText("This message changed");
  await expect(page.getByRole("button", { name: "Claim message" })).toHaveCount(
    0,
  );
});

test("explains Inbox availability on older services", async ({ page }) => {
  await inboxFixture(page, { scene: "unsupported" });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Inbox unavailable on this service" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "New message" }),
  ).toBeDisabled();
});
