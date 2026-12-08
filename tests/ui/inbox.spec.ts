import { expect, test } from "./support/test.js";
import {
  firstTeam,
  inboxAgents,
  inboxFixture,
  type InboxFixture,
} from "./fixtures/inbox.js";

test("opens a chronological conversation and loads older replies", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { threadReplies: 5 });
  const longReply = "unbroken".repeat(190);
  await page.evaluate((body) => {
    (window as unknown as InboxFixture).inboxState.replies[4].body = body;
  }, longReply);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", {
    name: "Review the onboarding copy Team · Studio Open",
    exact: true,
  });
  await row.click();
  await expect(page.getByRole("heading", { name: "5 replies" })).toBeVisible();
  const replies = page.getByRole("list", { name: "Replies" });
  await expect(replies.getByRole("listitem")).toHaveText([
    /Onboarding follow-up 4\./,
    /Onboarding follow-up 5\./,
  ]);
  const disclosure = page.getByRole("button", {
    name: "Show 3 earlier replies",
  });
  await expect(disclosure).toHaveAttribute("aria-expanded", "false");
  await disclosure.click();
  const hide = page.getByRole("button", { name: "Hide earlier replies" });
  await expect(hide).toHaveAttribute("aria-expanded", "true");
  await expect(replies.getByRole("listitem")).toHaveText([
    /Onboarding follow-up 2\./,
    /Onboarding follow-up 3\./,
    /Onboarding follow-up 4\./,
    /Onboarding follow-up 5\./,
  ]);
  const older = page.getByRole("button", { name: "Load older replies" });
  await older.focus();
  await older.press("Enter");
  await expect(replies.getByRole("listitem")).toHaveText([
    new RegExp(longReply),
    /Onboarding follow-up 2\./,
    /Onboarding follow-up 3\./,
    /Onboarding follow-up 4\./,
    /Onboarding follow-up 5\./,
  ]);
  await expect(
    page.getByRole("button", { name: "Load older replies" }),
  ).toHaveCount(0);
  await expect(replies).toBeFocused();
  await expect(
    page.getByRole("textbox", { name: "Write a reply" }),
  ).toBeInViewport();
  await hide.click();
  await expect(replies.getByRole("listitem")).toHaveText([
    /Onboarding follow-up 4\./,
    /Onboarding follow-up 5\./,
  ]);
  await expect(
    page.getByRole("button", { name: "Assign to me" }),
  ).toBeVisible();
  expect(
    await page
      .locator(".inbox-content")
      .evaluate((canvas) => canvas.scrollWidth <= canvas.clientWidth),
  ).toBe(true);
});

for (const [width, height] of [
  [900, 640],
  [1160, 800],
])
  test(`keeps the Inbox list usable alongside the reader at ${width}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    await inboxFixture(page);
    await page.getByRole("button", { name: "Inbox", exact: true }).click();
    const list = page.getByRole("list", { name: "Inbox messages" });
    const first = list.getByRole("button", {
      name: /^Review the onboarding copy/,
    });
    const second = list.getByRole("button", {
      name: /^Pick up the export investigation/,
    });
    const reader = page.getByRole("region", { name: "Reading pane" });
    await first.click();
    await expect(first).toHaveAttribute("aria-current", "true");
    await expect(second).toBeInViewport();
    await expect(
      reader.getByRole("heading", { name: "Review the onboarding copy" }),
    ).toBeVisible();
    await expect(reader.getByText("Team Cloud · Studio")).toBeVisible();
    await expect(reader).toHaveCSS("border-left-width", "1px");
    const listBox = await list.boundingBox();
    const readerBox = await reader.boundingBox();
    expect(listBox).not.toBeNull();
    expect(readerBox).not.toBeNull();
    expect(listBox!.x + listBox!.width).toBeLessThan(readerBox!.x);
    const draft = reader.getByRole("textbox", { name: "Write a reply" });
    const send = reader.getByRole("button", { name: "Send reply" });
    await expect(draft).toBeInViewport();
    await expect(send).toBeInViewport();
    const draftBox = (await draft.boundingBox())!;
    const sendBox = (await send.boundingBox())!;
    expect(sendBox.y).toBeGreaterThanOrEqual(draftBox.y + draftBox.height);
    expect(sendBox.x).toBeGreaterThan(draftBox.x + draftBox.width / 2);
    await second.click();
    await expect(second).toHaveAttribute("aria-current", "true");
    await expect(first).not.toHaveAttribute("aria-current", "true");
    await expect(
      reader.getByRole("heading", { name: "Pick up the export investigation" }),
    ).toBeVisible();
    await reader.getByRole("button", { name: "Back to Inbox" }).click();
    await expect(second).not.toHaveAttribute("aria-current", "true");
    await expect(second).toBeFocused();
  });

test("identifies source agents without hiding the author or sender", async ({
  page,
}) => {
  await inboxFixture(page, { threadReplies: 4, replyPageSize: 4 });
  await page.evaluate(() => {
    const { items, replies } = (window as unknown as InboxFixture).inboxState;
    Object.assign(items[0], {
      sourceAgent: "grok",
      sourceAgentFromConnection: true,
      author: "Release reviewer",
    });
    Object.assign(items[1], { sourceAgent: "codex" });
    Object.assign(items[2], { sourceAgent: "future-agent" });
    Object.assign(replies[0], { sourceAgent: "codex" });
    Object.assign(replies[1], { sourceAgent: "claude" });
    Object.assign(replies[2], { sourceAgent: "future-agent" });
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const list = page.getByRole("list", { name: "Inbox messages" });
  const sourcedRow = list.getByRole("button", {
    name: "Grok Bot Review the onboarding copy Team · Studio Open",
  });
  await expect(
    sourcedRow.getByRole("img", { name: "Grok Bot" }),
  ).toHaveAttribute("src", /\/source-icons\/grok\.jpg$/);
  const privateRow = list.getByRole("button", {
    name: "Codex Pick up the export investigation Private Cloud Open",
  });
  await expect(privateRow.getByRole("img", { name: "Codex" })).toHaveAttribute(
    "src",
    /\/source-icons\/codex\.svg$/,
  );
  const unknownRow = list.getByRole("button", {
    name: "future-agent Collect notes from the sync pilot Team · Research Assigned",
  });
  await expect(
    unknownRow.getByRole("img", { name: "future-agent" }),
  ).toBeVisible();
  await expect(
    list
      .getByRole("button", { name: /^Verify the empty project state/ })
      .getByRole("img"),
  ).toHaveCount(0);

  await sourcedRow.click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  const post = reader.locator(".inbox-post");
  await expect(post.getByRole("img", { name: "Grok Bot" })).toBeVisible();
  await expect(post.locator("strong")).toHaveText("Grok Bot");
  await expect(post.getByText("By Release reviewer")).toBeVisible();
  await expect(post.getByText("Via Avery Patel")).toBeVisible();
  const replies = reader.getByRole("list", { name: "Replies" });
  await expect(
    replies
      .getByRole("listitem")
      .filter({ hasText: "Onboarding follow-up 4." })
      .getByRole("img", { name: "Codex" }),
  ).toBeVisible();
  await expect(
    replies
      .getByRole("listitem")
      .filter({ hasText: "Onboarding follow-up 3." })
      .getByRole("img", { name: "Claude" }),
  ).toBeVisible();
  await reader.getByRole("button", { name: "Show 2 earlier replies" }).click();
  await expect(replies.getByRole("listitem")).toHaveCount(4);
  await expect(
    replies.getByRole("img", { name: "future-agent" }),
  ).toBeVisible();
  await expect(replies.getByRole("img")).toHaveCount(3);

  await unknownRow.click();
  await expect(post.locator("strong")).toHaveText("future-agent");
  await expect(post.getByText("Reported via Cameron Lee")).toBeVisible();
  await expect(post.getByRole("img", { name: "future-agent" })).toBeVisible();
});

test("assigns a specific agent and shows both parties in All and Assigned", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { assignableAgents: inboxAgents });
  await page.evaluate(() => {
    const [message] = (window as unknown as InboxFixture).inboxState.items;
    Object.assign(message, {
      sourceAgent: "grok",
      sourceAgentFromConnection: true,
    });
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const list = page.getByRole("list", { name: "Inbox messages" });
  const row = list.getByRole("button", { name: /Review the onboarding copy/ });
  await row.click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  const picker = reader.getByRole("button", { name: "Assign to agent" });
  await picker.focus();
  await picker.press("Enter");
  const menu = page.getByRole("menu", { name: "Assign to agent" });
  await expect(menu.getByRole("menuitem")).toHaveCount(3);
  await expect(
    menu.getByRole("menuitem", { name: inboxAgents[0].name, exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(picker).toBeFocused();
  await picker.press("Enter");
  const agent = inboxAgents[1];
  const target = menu.getByRole("menuitem", { name: agent.name, exact: true });
  await target.focus();
  await target.press("Enter");
  await expect(reader.getByText(`Assigned to ${agent.name}`)).toBeVisible();
  await expect(reader.getByText("Via Avery Patel")).toBeVisible();
  await expect(reader.getByRole("status", { name: "" })).toBeFocused();
  await expect(row.getByText("Sent by Grok Bot")).toBeVisible();
  await expect(row.getByText(`Assigned to ${agent.name}`)).toBeVisible();
  await page.getByRole("button", { name: "Assigned", exact: true }).click();
  await expect(row.getByText("Sent by Grok Bot")).toBeVisible();
  await expect(row.getByText(`Assigned to ${agent.name}`)).toBeVisible();
  for (const label of ["Sent by Grok Bot", `Assigned to ${agent.name}`]) {
    expect(
      await row
        .getByText(label)
        .evaluate((text) => text.scrollWidth <= text.clientWidth),
    ).toBe(true);
  }
  const updates = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls.filter(
      ({ action }) => action === "update",
    ),
  );
  expect(updates).toEqual([
    {
      action: "update",
      accountId: "account",
      serviceOrigin: "https://inbox.example.test",
      input: {
        id: "f0000000-0000-4000-8000-000000000001",
        action: "assign",
        expectedRevision: 1,
        agentConnectionId: agent.id,
      },
    },
  ]);

  await row.click();
  await reader.getByRole("button", { name: "Unassign" }).click();
  await expect(row).toHaveCount(0);
  await page.getByRole("button", { name: "All", exact: true }).click();
  await row.click();
  await expect(picker).toBeVisible();
  await expect(row.getByText(`Assigned to ${agent.name}`)).toHaveCount(0);
});

test("refreshes the agent picker when a selected connection is revoked", async ({
  page,
}) => {
  await inboxFixture(page, {
    assignableAgents: [{ ...inboxAgents[0], name: "Codex" }, inboxAgents[2]],
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /Review the onboarding copy/ });
  await row.click();
  const picker = page.getByRole("button", { name: "Assign to agent" });
  await picker.click();
  await page.evaluate(() => {
    (window as unknown as InboxFixture).inboxState.assignableAgents?.shift();
  });
  await page.getByRole("menuitem", { name: "Codex", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveText(
    "That agent is no longer available.",
  );
  await picker.click();
  await expect(
    page.getByRole("menuitem", { name: "Codex", exact: true }),
  ).toHaveCount(0);
  await page.getByRole("menuitem", { name: "Claude", exact: true }).click();
  await expect(row.getByText("Sent by Avery Patel")).toBeVisible();
  await expect(row.getByText("Assigned to Claude")).toBeVisible();
  await expect(page.getByRole("alert")).toHaveCount(0);
});

test("keeps human assignment available with no connected agents", async ({
  page,
}) => {
  await inboxFixture(page, { assignableAgents: [] });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /Review the onboarding copy/ })
    .click();
  await expect(
    page.getByRole("button", { name: "Assign to agent" }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Assign to me" }).click();
  await expect(page.getByText("Assigned to you")).toBeVisible();
});

test("retries an unconfirmed reply without duplicating it and moves the thread to the top", async ({
  page,
  browserName,
}) => {
  await inboxFixture(page, { failReplyOnce: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Pick up the export investigation/ })
    .click();
  const input = page.getByRole("textbox", { name: "Write a reply" });
  const send = page.getByRole("button", { name: "Send reply" });
  await expect(input).toBeEditable();
  await expect(send).toBeDisabled();
  await input.fill("x".repeat(8001));
  await send.click();
  await expect(page.getByRole("alert")).toHaveText(
    "Use at most 8,000 characters.",
  );
  const draft = "I’ll compare the exports before the next review.";
  await input.fill(draft);
  // WebKit skips buttons when macOS full keyboard access is off.
  if (browserName === "webkit") await send.focus();
  else await input.press("Tab");
  await expect(send).toBeFocused();
  await send.press("Enter");
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t confirm your reply",
  );
  await expect(input).toHaveValue(draft);
  await send.click();
  const replies = page.getByRole("list", { name: "Replies" });
  await expect(replies.getByRole("listitem")).toHaveCount(1);
  await expect(replies.getByRole("listitem")).toContainText(draft);
  await expect(
    page.getByRole("heading", { name: "1 reply", exact: true }),
  ).toBeVisible();
  await expect(input).toHaveValue("");
  await expect(input).toBeFocused();
  const sends = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls.filter(
      ({ action }) => action === "reply",
    ),
  );
  expect(sends).toHaveLength(2);
  expect(sends[0]).toEqual(sends[1]);
  expect(sends[0]).toMatchObject({
    accountId: "account",
    serviceOrigin: "https://inbox.example.test",
    input: { body: draft },
  });
  await page.getByRole("button", { name: "Back to Inbox" }).click();
  await expect(
    page
      .getByRole("list", { name: "Inbox messages" })
      .getByRole("button")
      .first(),
  ).toHaveAccessibleName("Pick up the export investigation Private Cloud Open");
});

test("refreshes the selected message and its replies from the Inbox toolbar", async ({
  page,
}) => {
  await inboxFixture(page, { threadReplies: 1 });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /^Review the onboarding copy/ });
  await row.click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  await expect(reader.getByText("Onboarding follow-up 1.")).toBeVisible();
  await page.evaluate(() => {
    const state = (window as unknown as InboxFixture).inboxState;
    state.items[0].body = "Updated onboarding plan.";
    state.replies[0].body = "Updated reply.";
  });
  await page
    .getByRole("button", { name: "Refresh Inbox", exact: true })
    .click();
  await expect(reader.getByText("Updated onboarding plan.")).toBeVisible();
  await expect(reader.getByText("Updated reply.")).toBeVisible();
  await expect(row).toHaveAttribute("aria-current", "true");
});

test("scrolls a completed long post with the keyboard even when it has no replies or metadata", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { legacyThreads: true });
  await page.evaluate(() => {
    const message = (window as unknown as InboxFixture).inboxState.items[0];
    message.status = "done";
    message.metadata = {};
    message.body = "Notes from the onboarding review.\n\n".repeat(45);
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  const scroll = page.getByRole("region", {
    name: "Message and replies",
    exact: true,
  });
  await expect(
    scroll.getByRole("heading", { name: "Review the onboarding copy" }),
  ).toBeVisible();
  await scroll.focus();
  await expect(scroll).toBeFocused();
  await scroll.press("PageDown");
  await expect
    .poll(() => scroll.evaluate((panel) => panel.scrollTop))
    .toBeGreaterThan(0);
});

test("leaves the existing reader available on a service without replies", async ({
  page,
}) => {
  await inboxFixture(page, { legacyThreads: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  await expect(
    page.getByRole("heading", { name: "Review the onboarding copy" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Assign to me" }),
  ).toBeVisible();
  await expect(
    page.getByRole("textbox", { name: "Write a reply" }),
  ).toHaveCount(0);
  const called = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls.some(
      ({ action }) => action === "replies",
    ),
  );
  expect(called).toBe(false);
});

test("recovers from a reply read error without hiding the original message", async ({
  page,
}) => {
  await inboxFixture(page, { threadReplies: 1, replyRead: "error" });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  await expect(
    page.getByRole("heading", { name: "Review the onboarding copy" }),
  ).toBeVisible();
  await expect(page.getByRole("alert")).toHaveText("Couldn’t load replies.");
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByRole("list", { name: "Replies" })).toContainText(
    "Onboarding follow-up 1.",
  );
});

test("keeps server order when a retried reply is older than the latest page", async ({
  page,
}) => {
  await inboxFixture(page, { failReplyOnce: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Pick up the export investigation/ })
    .click();
  const input = page.getByRole("textbox", { name: "Write a reply" });
  const send = page.getByRole("button", { name: "Send reply" });
  const draft = "The original reply was accepted.";
  await expect(input).toBeEditable();
  await input.fill(draft);
  await send.click();
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t confirm your reply",
  );
  await page.evaluate(() => {
    const state = (window as unknown as InboxFixture).inboxState;
    const messageId = state.replies[0].messageId;
    state.replies.unshift(
      {
        id: "later-two",
        messageId,
        authorName: "Avery Patel",
        createdAt: "2026-11-20T10:34:00Z",
        body: "Later reply two.",
      },
      {
        id: "later-one",
        messageId,
        authorName: "Cameron Lee",
        createdAt: "2026-11-20T10:33:00Z",
        body: "Later reply one.",
      },
    );
    let release = () => {};
    const wait = new Promise<void>((resolve) => {
      release = resolve;
    });
    state.replyReadGate = { wait, release };
  });
  await send.click();
  const replies = page.getByRole("list", { name: "Replies" });
  await expect(input).toHaveValue("");
  await expect(replies).toHaveCount(0);
  await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.replyReadGate?.release(),
  );
  await expect(replies.getByRole("listitem")).toHaveText([
    /Later reply one\./,
    /Later reply two\./,
  ]);
  await page.getByRole("button", { name: "Show earlier replies" }).click();
  await expect(replies.getByRole("listitem")).toHaveText([
    new RegExp(draft),
    /Later reply one\./,
    /Later reply two\./,
  ]);
});

for (const action of ["read", "replies"] as const)
  test(`hides cached thread content after access to ${action} is denied`, async ({
    page,
  }) => {
    await inboxFixture(page, { threadReplies: 1 });
    await page.getByRole("button", { name: "Inbox", exact: true }).click();
    await page
      .getByRole("button", { name: /^Review the onboarding copy/ })
      .click();
    await expect(page.getByRole("list", { name: "Replies" })).toContainText(
      "Onboarding follow-up 1.",
    );
    await page.evaluate((action) => {
      (window as unknown as InboxFixture).inboxState.readFailures[action] =
        "unavailable";
      window.dispatchEvent(new Event("visibilitychange"));
    }, action);
    await expect(
      page.getByRole("heading", { name: "Message unavailable" }),
    ).toBeVisible();
    await expect(page.getByText("Onboarding follow-up 1.")).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: "Assign to me" }),
    ).toHaveCount(0);
    await expect(
      page.getByRole("textbox", { name: "Write a reply" }),
    ).toHaveCount(0);
  });

test("keeps a reply draft through transient refresh failures", async ({
  page,
}) => {
  await inboxFixture(page, { threadReplies: 1 });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  const input = page.getByRole("textbox", { name: "Write a reply" });
  await expect(input).toBeEditable();
  await input.fill("Keep my reply.");
  await page.evaluate(() => {
    const { readFailures } = (window as unknown as InboxFixture).inboxState;
    readFailures.read = "request_failed";
    readFailures.replies = "request_failed";
    window.dispatchEvent(new Event("visibilitychange"));
  });
  await expect(page.getByRole("alert")).toHaveText("Couldn’t load replies.");
  await expect(input).toHaveValue("Keep my reply.");
  await expect(page.getByRole("list", { name: "Replies" })).toContainText(
    "Onboarding follow-up 1.",
  );
});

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
  await expect(row).toHaveAccessibleName(
    `${"Title".repeat(32)} Team · ${"Project".repeat(26)} Open`,
  );
  await row.click();
  await expect(page.locator(".inbox-reader-body")).toHaveText(body);
  await expect(page.locator(".inbox-reader-meta bdi")).toHaveText([
    /Release/,
    "Avery Patel",
  ]);
  expect(await fits()).toBe(true);
});

test("assigns, unassigns, and completes a message using the latest revision", async ({
  page,
}) => {
  await inboxFixture(page);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /Review the onboarding copy/ });
  const reader = page.getByRole("region", { name: "Reading pane" });
  await row.click();
  await expect(
    page.getByRole("button", { name: "Back to Inbox" }),
  ).toBeFocused();
  await expect(
    reader.getByText(/The new welcome screen is ready/),
  ).toBeVisible();
  await page.getByRole("button", { name: "Assign to me" }).click();
  await expect(reader.getByText("Assigned", { exact: true })).toBeVisible();
  await expect(reader.getByText("Assigned to you")).toBeVisible();
  await expect(row.getByText("Assigned", { exact: true })).toBeVisible();
  await page.getByRole("button", { name: "Unassign", exact: true }).click();
  await expect(reader.getByText("Open", { exact: true })).toBeVisible();
  await expect(reader.getByText("Assigned to you")).toHaveCount(0);
  await page.getByRole("button", { name: "Assign to me" }).click();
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

test("reloads an assignment made by another team member", async ({ page }) => {
  await inboxFixture(page, { conflict: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const row = page.getByRole("button", { name: /Review the onboarding copy/ });
  await row.click();
  await page.getByRole("button", { name: "Assign to me" }).click();
  await expect(page.getByText("Assigned to Cameron Lee")).toBeVisible();
  await expect(page.getByRole("alert")).toContainText("This message changed");
  await expect(page.getByRole("button", { name: "Assign to me" })).toHaveCount(
    0,
  );
  await expect(
    page.getByRole("button", { name: "Unassign", exact: true }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: "Assigned", exact: true }).click();
  await expect(row).toBeVisible();
  await expect(
    page.getByRole("button", { name: /Pick up the export investigation/ }),
  ).toHaveCount(0);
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
      name: "Review the release notes Team · Studio Open",
      exact: true,
    })
    .click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  await expect(reader.locator(".inbox-post .inbox-avatar")).toHaveText("RA");
  await expect(
    reader.getByText("By Release assistant", { exact: true }),
  ).toBeVisible();
  await expect(reader.getByText("Sent by You", { exact: true })).toBeVisible();
  await reader.getByText("Metadata", { exact: true }).press("Enter");
  const json = reader.locator(".inbox-metadata-json");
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
  const reader = page.getByRole("region", { name: "Reading pane" });
  await expect(
    reader.getByText("Read this private handoff.", { exact: true }),
  ).toBeVisible();
  await expect(reader.getByText("You", { exact: true })).toBeVisible();
  await expect(reader.getByText("Metadata", { exact: true })).toHaveCount(0);
  await expect(
    reader.getByRole("button", { name: "Assign to agent" }),
  ).toHaveCount(0);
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
