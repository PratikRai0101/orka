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

test("keeps a long message and an isolated sender within the compact inbox", async ({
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
    message.author = "Release \u202e" + "Review".repeat(17);
  }, body);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /^TitleTitleTitle/ });
  await expect(row).toBeVisible();
  const fits = () =>
    page
      .locator(".inbox-content")
      .evaluate((canvas) => canvas.scrollWidth <= canvas.clientWidth);
  expect(await fits()).toBe(true);
  const sender = row.locator(".inbox-row-sender");
  await expect(sender.locator("bdi")).toHaveText("Avery Patel");
  await expect(sender).toHaveAttribute("title", "Avery Patel");
  expect(
    await sender.evaluate(
      (element) => element.scrollWidth <= element.clientWidth,
    ),
  ).toBe(true);
  await expect(row.locator(".inbox-row-author bdi")).toContainText("Release");
  await row.click();
  await expect(page.locator(".inbox-reader-body")).toHaveText(body);
  await expect(page.locator(".inbox-reader-meta bdi")).toHaveText([
    /Release/,
    "Avery Patel",
  ]);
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

for (const { change, before, after, metadata: expectedMetadata } of [
  {
    change: "reordering metadata keys",
    before: '{"repository":"docs","review":[{"state":"draft","id":1},2,3]}',
    after:
      '{ "review": [ { "id": 1, "state": "draft" }, 2, 3 ], "repository": "docs" }',
    metadata: { repository: "docs", review: [{ id: 1, state: "draft" }, 2, 3] },
  },
  {
    change: "adding an empty metadata object",
    before: "",
    after: "{}",
  },
]) {
  test(`routes explicitly and retries an unconfirmed send after ${change}`, async ({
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
    await dialog.getByText("Author and metadata", { exact: true }).click();
    const metadata = dialog.getByRole("textbox", {
      name: "Metadata (optional)",
    });
    await metadata.fill(before);
    await send.click();
    await expect(dialog.getByRole("alert")).toContainText(
      "Couldn’t confirm delivery",
    );
    await metadata.fill(after);
    await send.click();
    await expect(dialog).toHaveCount(0);
    await expect(
      page.getByRole("button", {
        name: /Follow up on the pilot Team · Studio/,
      }),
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
    expect(sends[0]?.input.metadata).toEqual(expectedMetadata);
  });
}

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

test("sends an author and JSON metadata while keeping the signed-in sender visible", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page.getByRole("button", { name: "New message" }).click();
  const dialog = page.getByRole("dialog", { name: "New message" });
  await dialog
    .getByRole("combobox", { name: "Destination" })
    .selectOption(firstTeam);
  const title = dialog.getByRole("textbox", { name: "Title" });
  await title.fill("Review the release notes");
  await dialog
    .getByRole("textbox", { name: "Message" })
    .fill("Check the sample notes for stale links.");
  const author = dialog.getByRole("textbox", {
    name: "Author name (optional)",
  });
  await expect(author).toBeHidden();
  await dialog.getByText("Author and metadata", { exact: true }).press("Enter");
  await author.fill("Release assistant");
  const input = dialog.getByRole("textbox", { name: "Metadata (optional)" });
  const send = dialog.getByRole("button", { name: "Send message" });
  await input.fill("[]");
  await send.click();
  await expect(input).toBeFocused();
  await expect(dialog.getByText("Enter a valid JSON object.")).toBeVisible();
  await expect(title).toHaveValue("Review the release notes");

  await input.fill('{"runId":1e400}');
  await send.click();
  await expect(
    dialog.getByText("Enter large numbers as JSON strings."),
  ).toBeVisible();

  await input.fill('{"projectName":"Different project"}');
  await send.click();
  await expect(
    dialog.getByText(
      "Orka fills in the project ID and name for team messages.",
    ),
  ).toBeVisible();

  await input.fill(JSON.stringify({ text: "\u2028\u2029".repeat(682) }));
  await send.click();
  await expect(dialog.getByText("Use at most 8 KB of metadata.")).toBeVisible();

  const metadata = {
    repositoryName: "docs",
    review: { references: ["readme.md", "unbroken".repeat(620)], draft: true },
  };
  await input.fill(JSON.stringify(metadata));
  await send.click();
  await expect(dialog).toHaveCount(0);
  const calls = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls.filter(
      ({ action }) => action === "send",
    ),
  );
  expect(calls).toHaveLength(1);
  expect(calls[0]?.input).toMatchObject({
    projectId: firstTeam,
    author: "Release assistant",
    metadata,
  });

  await page
    .getByRole("button", {
      name: /Review the release notes Team · Studio By Release assistant Sent by You/,
    })
    .click();
  await expect(
    page.getByText("By Release assistant", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("Sent by You", { exact: true })).toBeVisible();
  await page.getByText("Metadata", { exact: true }).press("Enter");
  const json = page.locator(".inbox-metadata-json");
  await expect(json).toContainText('"projectName": "Studio"');
  expect(JSON.parse((await json.textContent()) ?? "")).toEqual({
    ...metadata,
    projectId: firstTeam,
    projectName: "Studio",
  });
  expect(
    await page
      .locator(".inbox-content")
      .evaluate((element) => element.scrollWidth <= element.clientWidth),
  ).toBe(true);
});

test("sends and reads a message when the service has the original Inbox fields", async ({
  page,
}) => {
  await inboxFixture(page, { legacyDetails: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page.getByRole("button", { name: "New message" }).click();
  const dialog = page.getByRole("dialog", { name: "New message" });
  await expect(
    dialog.getByText("Author and metadata", { exact: true }),
  ).toHaveCount(0);
  await dialog
    .getByRole("combobox", { name: "Destination" })
    .selectOption("private");
  await dialog
    .getByRole("textbox", { name: "Title" })
    .fill("Legacy Inbox message");
  await dialog
    .getByRole("textbox", { name: "Message" })
    .fill("Read this private handoff.");
  await dialog.getByRole("button", { name: "Send message" }).click();
  await expect(dialog).toHaveCount(0);
  await page
    .getByRole("button", { name: /Legacy Inbox message Private Cloud/ })
    .click();
  await expect(
    page.getByText("Read this private handoff.", { exact: true }),
  ).toBeVisible();
  await expect(page.getByText("Sent by You", { exact: true })).toBeVisible();
  await expect(page.getByText("Metadata", { exact: true })).toHaveCount(0);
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
