import { expect, test } from "./support/test.js";
import {
  firstTeam,
  inboxAgents,
  inboxChart,
  inboxChartPng,
  inboxFixture,
  type InboxFixture,
} from "./fixtures/inbox.js";
import { settled } from "./fixtures/preview-card.js";
import { resourceLibraryFixture } from "./fixtures/resource-library.js";

const sampleImageUpload = {
  name: inboxChart.name,
  mimeType: inboxChart.contentType,
  buffer: Buffer.from(inboxChartPng, "base64"),
};

test("formats Inbox Markdown and links remote images without loading them", async ({
  page,
}) => {
  await inboxFixture(page, { threadReplies: 1, sampleImage: true });
  const remoteImageRequests: string[] = [];
  await page.route("https://example.invalid/drawing.png", (route) => {
    remoteImageRequests.push(route.request().url());
    return route.abort();
  });
  await page.evaluate(() => {
    const { items, replies } = (window as unknown as InboxFixture).inboxState;
    items[0].body = [
      "## Review notes",
      "",
      "First line",
      "Second line with **bold**, *emphasis*, and `inline code`.",
      "",
      "1. Review the welcome screen",
      "2. Check the keyboard flow",
      "",
      "> The sample is ready.",
      "",
      "```text",
      "example output",
      "```",
      "",
      "| Screen | Result |",
      "| --- | --- |",
      "| Welcome | Ready |",
      "",
      "[Reference](https://example.invalid/reference)",
      "![External drawing](https://example.invalid/drawing.png)",
      "[Unsupported link](javascript:disabled)",
      "",
      "<strong>Raw HTML</strong>",
      "",
      "Literal handoff status: <pending>.",
    ].join("\n");
    replies[0].body = "**Review complete.**\nKeyboard flow works.";
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  await expect(
    reader.getByRole("heading", { name: "Review notes" }),
  ).toBeVisible();
  const markdown = reader.locator(".inbox-reader-body");
  await expect(markdown.locator("p").first()).toContainText(
    /First line\nSecond line/,
  );
  await expect(markdown.locator("p").first()).toHaveCSS(
    "white-space",
    "pre-wrap",
  );
  await expect(markdown.locator("strong")).toHaveText("bold");
  await expect(
    markdown.getByText("Literal handoff status: <pending>."),
  ).toBeVisible();
  await expect(
    markdown.getByText("<strong>Raw HTML</strong>", { exact: true }),
  ).toBeVisible();
  await expect(markdown.locator("pending")).toHaveCount(0);
  await expect(markdown.locator("em")).toHaveText("emphasis");
  await expect(markdown.locator("p code")).toHaveText("inline code");
  await expect(markdown.getByRole("listitem")).toHaveCount(2);
  await expect(markdown.locator("blockquote")).toHaveText(
    "The sample is ready.",
  );
  await expect(markdown.locator("pre code")).toHaveText("example output");
  await expect(markdown.getByRole("cell", { name: "Welcome" })).toBeVisible();
  await expect(
    markdown.getByRole("link", { name: "Reference" }),
  ).toHaveAttribute("target", "_blank");
  const externalImage = markdown.getByRole("link", {
    name: "External drawing",
  });
  await expect(externalImage).toHaveAttribute(
    "href",
    "https://example.invalid/drawing.png",
  );
  await expect(externalImage).toHaveAttribute("rel", "noopener noreferrer");
  await expect(markdown.locator("img")).toHaveCount(0);
  expect(remoteImageRequests).toEqual([]);
  await expect(
    markdown.getByRole("link", { name: "Unsupported link" }),
  ).toHaveCount(0);
  await expect(reader.locator(".inbox-reply-body strong")).toHaveText(
    "Review complete.",
  );

  const preview = reader.getByRole("button", {
    name: `Preview image: ${inboxChart.name}`,
  });
  await expect(preview.getByRole("img")).toHaveJSProperty("naturalWidth", 384);
  await preview.click();
  const viewer = page.getByRole("dialog", { name: inboxChart.name });
  const previewImage = viewer.getByRole("img", { name: inboxChart.name });
  await expect(previewImage).toBeVisible();
  await settled(viewer);
  expect((await previewImage.boundingBox())?.width).toBe(384);
  await expect(
    viewer.getByRole("region", { name: "Image preview" }),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(viewer).toHaveCount(0);
  await expect(preview).toBeFocused();
});

test("fits an oversized Inbox attachment inside its preview", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { sampleImage: true });
  await page.evaluate((imageId) => {
    const canvas = document.createElement("canvas");
    canvas.width = 1600;
    canvas.height = 1080;
    const context = canvas.getContext("2d")!;
    context.fillStyle = "#e1eaf1";
    context.fillRect(0, 0, canvas.width, canvas.height);
    context.strokeStyle = "#275572";
    context.lineWidth = 24;
    context.strokeRect(12, 12, canvas.width - 24, canvas.height - 24);
    context.font = "64px sans-serif";
    context.fillStyle = "#1d3849";
    context.fillText("Synthetic attachment", 56, 120);
    context.fillText("Right edge", 1240, 545);
    context.fillText("Bottom edge", 56, 1005);
    (window as unknown as InboxFixture).inboxState.imageData[imageId] =
      canvas.toDataURL("image/png");
  }, inboxChart.id);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  const preview = page.getByRole("button", {
    name: `Preview image: ${inboxChart.name}`,
  });
  await preview.click();
  const dialog = page.getByRole("dialog", { name: inboxChart.name });
  const image = dialog.getByRole("img", { name: inboxChart.name });
  await expect(image).toHaveJSProperty("naturalWidth", 1600);
  await settled(dialog);
  const region = dialog.getByRole("region", { name: "Image preview" });
  for (const viewport of [
    { width: 900, height: 640 },
    { width: 1160, height: 800 },
  ]) {
    await page.setViewportSize(viewport);
    const size = (await image.boundingBox())!;
    expect(size.width / size.height).toBeCloseTo(1600 / 1080, 2);
    const overflow = await region.evaluate((element) => ({
      x: element.scrollWidth - element.clientWidth,
      y: element.scrollHeight - element.clientHeight,
    }));
    expect(overflow).toEqual({ x: 0, y: 0 });
  }

  const fittedFrame = await dialog.boundingBox();
  const actualSize = dialog.getByRole("button", { name: "Actual size" });
  await actualSize.press("Enter");
  expect((await image.boundingBox())?.width).toBe(1600);
  expect(await dialog.boundingBox()).toEqual(fittedFrame);
  const fit = dialog.getByRole("button", { name: "Fit to window" });
  await expect(fit).toBeFocused();
  await region.press("ArrowRight");
  await expect
    .poll(() => region.evaluate((element) => element.scrollLeft))
    .toBeGreaterThan(0);
  await fit.press("Enter");
  await expect(actualSize).toBeFocused();
  expect((await image.boundingBox())!.width).toBeLessThan(1600);
  expect(await dialog.boundingBox()).toEqual(fittedFrame);

  await actualSize.press("Enter");
  await page.keyboard.press("Escape");
  await expect(preview).toBeFocused();
  await preview.press("Enter");
  await expect(actualSize).toBeVisible();
  expect((await image.boundingBox())!.width).toBeLessThan(1600);
});

test("sends images in new messages and replies from the Inbox", async ({
  page,
}) => {
  await inboxFixture(page, { imagesSupported: true, failReplyOnce: true });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page.getByRole("button", { name: "New message", exact: true }).click();
  const composer = page.getByRole("dialog", { name: "New message" });
  await composer.getByLabel("Destination").selectOption("private");
  await composer
    .getByRole("textbox", { name: "Title" })
    .fill("Synthetic chart");
  await composer
    .getByRole("textbox", { name: "Message" })
    .fill("See the chart.");
  const picker = composer.locator('input[type="file"]');
  const selecting = page.waitForEvent("filechooser");
  await composer.getByRole("button", { name: "Attach images" }).click();
  const chooser = await selecting;
  expect(chooser.isMultiple()).toBe(true);
  await chooser.setFiles({
    ...sampleImageUpload,
    name: "too-big.png",
    buffer: Buffer.alloc(768 * 1024 + 1),
  });
  await expect(composer.getByRole("alert")).toContainText("768 KB per image");
  const secondImage = "second-chart.png";
  await picker.setInputFiles([
    sampleImageUpload,
    { ...sampleImageUpload, name: secondImage },
  ]);
  await expect(
    composer
      .getByRole("list", { name: "Selected images" })
      .getByRole("listitem"),
  ).toHaveCount(2);
  await composer.getByRole("button", { name: "Send message" }).click();
  await expect(composer).toHaveCount(0);
  await page.getByRole("button", { name: /^Synthetic chart/ }).click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  await expect(
    reader.getByRole("img", { name: inboxChart.name }),
  ).toHaveJSProperty("naturalWidth", 384);
  await expect(reader.getByRole("img", { name: secondImage })).toHaveJSProperty(
    "naturalWidth",
    384,
  );
  await reader
    .getByRole("textbox", { name: "Write a reply" })
    .fill("*Updated* chart.");
  const replyImage = "reply-chart.png";
  await reader
    .locator('input[type="file"]')
    .setInputFiles({ ...sampleImageUpload, name: replyImage });
  await reader.getByRole("textbox", { name: "Write a reply" }).press("Enter");
  await expect(
    reader.getByText("Couldn’t confirm your reply.", { exact: false }),
  ).toBeVisible();
  await reader.getByRole("button", { name: "Retry reply" }).click();
  const reply = reader.getByRole("list", { name: "Replies" });
  await expect(reply.getByRole("img", { name: replyImage })).toHaveJSProperty(
    "naturalWidth",
    384,
  );
  await expect(reply.locator("em")).toHaveText("Updated");
  const calls = await page.evaluate(() =>
    (window as unknown as InboxFixture).inboxState.calls.filter(
      ({ action }) => action === "send" || action === "reply",
    ),
  );
  expect(calls[0].input.images).toEqual([
    {
      name: inboxChart.name,
      contentType: inboxChart.contentType,
      data: inboxChartPng,
    },
    {
      name: secondImage,
      contentType: inboxChart.contentType,
      data: inboxChartPng,
    },
  ]);
  expect(calls[1].input.images).toEqual([
    {
      name: replyImage,
      contentType: inboxChart.contentType,
      data: inboxChartPng,
    },
  ]);
  expect(calls[1].input).toEqual(calls[2].input);
});

test("keeps a long subject and four reply attachments from crowding out the thread", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { imagesSupported: true });
  await page.evaluate(() => {
    (window as unknown as InboxFixture).inboxState.items[0].title = "W".repeat(
      160,
    );
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page.getByRole("button", { name: /^WWWW/ }).click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  const draft = reader.getByRole("textbox", { name: "Write a reply" });
  const text = "Validation notes for the release.\n\n".repeat(50);
  await draft.fill(text);
  const files = Array.from({ length: 4 }, (_, index) => ({
    ...sampleImageUpload,
    name: `release-${index}-${"x".repeat(140)}.png`,
  }));
  await reader.locator('input[type="file"]').setInputFiles(files);
  const attachments = reader.getByRole("list", { name: "Selected images" });
  await expect(attachments.getByRole("listitem")).toHaveCount(4);
  const scroll = reader.getByRole("region", { name: "Message and replies" });
  await expect(
    reader.getByText(/The new welcome screen is ready/),
  ).toBeInViewport();
  expect((await scroll.boundingBox())!.height).toBeGreaterThan(100);
  await expect(
    reader.getByRole("button", { name: "Send reply" }),
  ).toBeInViewport();
  await page.setViewportSize({ width: 1056, height: 640 });
  await expect(page.locator(".inbox-content")).toHaveAttribute(
    "data-layout",
    "reading",
  );
  const toolbar = page.locator(".inbox-toolbar");
  const filters = (await toolbar
    .getByRole("group", { name: "Message status" })
    .boundingBox())!;
  const refresh = (await toolbar
    .getByRole("button", { name: "Refresh Inbox" })
    .boundingBox())!;
  expect(filters.y + filters.height / 2).toBeCloseTo(
    refresh.y + refresh.height / 2,
    0,
  );
  await expect(
    reader.getByRole("heading", { name: "W".repeat(160) }),
  ).toHaveAttribute("title", "W".repeat(160));
  expect((await scroll.boundingBox())!.height).toBeGreaterThan(100);
  await expect(
    reader.getByRole("button", { name: "Send reply" }),
  ).toBeInViewport();
  const last = files.at(-1)!;
  await expect(attachments.getByText(last.name)).toHaveAttribute(
    "title",
    last.name,
  );
  await attachments
    .getByRole("button", { name: `Remove ${last.name}` })
    .click();
  await expect(attachments.getByRole("listitem")).toHaveCount(3);
  await expect(
    reader.getByRole("button", { name: "Attach images" }),
  ).toBeFocused();
  await expect(draft).toHaveValue(text);
});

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
    name: /^Review the onboarding copy Team · Studio Open/,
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

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 1056, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`matches the Memories workspace surface and toolbar insets at ${viewport.width}px`, async ({
    context,
    page,
  }) => {
    const memories = await context.newPage();
    await memories.setViewportSize(viewport);
    await resourceLibraryFixture(memories);
    await memories.getByRole("button", { name: /^Memories/ }).click();
    const memoryToolbar = memories.getByRole("group", {
      name: "memories tools",
    });
    await expect(memoryToolbar).toBeVisible();

    await page.setViewportSize(viewport);
    await inboxFixture(page);
    await page.getByRole("button", { name: "Inbox", exact: true }).click();
    const status = page.getByRole("group", { name: "Message status" });
    await expect(status).toBeVisible();

    function insets(control: Element) {
      const header = control
        .closest("main")!
        .querySelector(".workspace-header")!
        .getBoundingClientRect();
      const box = control.getBoundingClientRect();
      return { left: box.left - header.left, top: box.top - header.bottom };
    }

    const panelColor = await memories
      .locator("main")
      .evaluate((main) => getComputedStyle(main).backgroundColor);
    const listColor = await page
      .locator(".inbox-list-pane")
      .evaluate((pane) => {
        const color = getComputedStyle(pane).backgroundColor;
        return color === "rgba(0, 0, 0, 0)"
          ? getComputedStyle(pane.closest("main")!).backgroundColor
          : color;
      });
    expect({
      background: listColor,
      toolbar: await status.evaluate(insets),
    }).toEqual({
      background: panelColor,
      toolbar: await memoryToolbar.evaluate(insets),
    });
    expect(
      await page
        .locator(".inbox-toolbar")
        .evaluate((toolbar) => toolbar.scrollWidth <= toolbar.clientWidth),
    ).toBe(true);
  });
}

test("keeps the Inbox list usable alongside the reading pane", async ({
  page,
}) => {
  await inboxFixture(page, { imagesSupported: true });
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
  await expect(first.locator(".inbox-row-title")).toHaveCSS(
    "-webkit-line-clamp",
    "2",
  );
  await expect(second).toBeInViewport();
  await expect(
    reader.getByRole("heading", { name: "Review the onboarding copy" }),
  ).toBeVisible();
  await expect(reader.getByText("Team · Studio")).toBeVisible();
  await expect(reader).toHaveCSS("border-left-width", "1px");
  await expect(page.locator(".workspace-header")).toContainText("New message");
  await expect(
    page
      .locator(".inbox-list-pane")
      .getByRole("button", { name: "Refresh Inbox" }),
  ).toBeVisible();
  await expect(page.locator(".inbox-list-footer")).toHaveText("4 messages");
  await expect(first.locator("time")).toBeVisible();
  await expect(reader.locator(".inbox-post .inbox-markdown")).toHaveCSS(
    "font-size",
    "14px",
  );
  await expect(reader.locator(".inbox-reader-refresh")).toBeHidden();
  const listBox = await list.boundingBox();
  const listPaneBox = await page.locator(".inbox-list-pane").boundingBox();
  const readerBox = await reader.boundingBox();
  expect(listBox).not.toBeNull();
  expect(readerBox).not.toBeNull();
  expect(listBox!.x + listBox!.width).toBeLessThan(readerBox!.x);
  expect(listPaneBox!.x + listPaneBox!.width).toBeCloseTo(readerBox!.x, 0);
  expect(readerBox!.width).toBeGreaterThan(listPaneBox!.width * 1.8);
  const draft = reader.getByRole("textbox", { name: "Write a reply" });
  const send = reader.getByRole("button", { name: "Send reply" });
  await expect(draft).toBeInViewport();
  await expect(send).toBeInViewport();
  const draftBox = (await draft.boundingBox())!;
  const sendBox = (await send.boundingBox())!;
  const attachBox = (await reader
    .getByRole("button", { name: "Attach images" })
    .boundingBox())!;
  expect(Math.abs(sendBox.y - attachBox.y)).toBeLessThan(8);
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

test("uses the full reader width for the Inbox message header", async ({
  page,
}) => {
  await page.setViewportSize({ width: 2048, height: 850 });
  await inboxFixture(page);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();

  const reader = page.getByRole("region", { name: "Reading pane" });
  await expect(
    reader.getByRole("heading", { name: "Review the onboarding copy" }),
  ).toBeVisible();
  const layout = await reader
    .getByRole("button", { name: "Back to Inbox" })
    .evaluate((button) => {
      const header = button.closest("header")!;
      const bounds = header.getBoundingClientRect();
      return {
        availableWidth: header.parentElement!.clientWidth,
        headerWidth: bounds.width,
        closeInset: bounds.right - button.getBoundingClientRect().right,
        paddingRight: parseFloat(getComputedStyle(header).paddingRight),
      };
    });
  expect(layout.headerWidth).toBeCloseTo(layout.availableWidth, 0);
  expect(layout.closeInset).toBeCloseTo(layout.paddingRight, 0);
});

test("focuses the thread at compact widths and keeps the subject pinned while scrolling", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { threadReplies: 2 });
  await page.evaluate(() => {
    const { items, replies } = (window as unknown as InboxFixture).inboxState;
    items[0].body = "A long message. ".repeat(400);
    replies[0].body = "A long follow-up. ".repeat(50);
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const list = page.getByRole("list", { name: "Inbox messages" });
  const row = list.getByRole("button", { name: /^Review the onboarding copy/ });
  await row.press("Enter");
  const reader = page.getByRole("region", { name: "Reading pane" });
  const back = reader.getByRole("button", { name: "Back to Inbox" });
  await expect(back).toBeFocused();
  await expect(list).toBeHidden();
  await expect(
    page
      .locator(".workspace-header")
      .getByRole("button", { name: "New message" }),
  ).toBeVisible();
  await expect(
    reader.getByRole("complementary", { name: "Thread details" }),
  ).toBeVisible();
  await expect(reader).toHaveCSS("border-left-width", "0px");
  const heading = reader.getByRole("heading", {
    name: "Review the onboarding copy",
  });
  const scroll = reader.getByRole("region", { name: "Message and replies" });
  const top = (await heading.boundingBox())!.y;
  expect(
    await scroll.evaluate((pane) => {
      pane.scrollTop = pane.scrollHeight;
      return pane.scrollTop;
    }),
  ).toBeGreaterThan(0);
  expect((await heading.boundingBox())!.y).toBe(top);
  await expect(heading).toBeInViewport();
  await expect(reader.getByText("Open", { exact: true })).toBeInViewport();
  await expect(
    reader.getByRole("textbox", { name: "Write a reply" }),
  ).toBeInViewport();
  const replies = reader.getByRole("list", { name: "Replies" });
  await expect(replies.getByRole("listitem")).toHaveCount(2);
  const connectors = await replies
    .getByRole("listitem")
    .evaluateAll((rows) =>
      rows.map((row) => [
        getComputedStyle(row, "::before").content,
        getComputedStyle(row, "::after").content,
      ]),
    );
  expect(connectors).toEqual([
    ["none", '""'],
    ["none", "none"],
  ]);
  await back.press("Enter");
  await expect(row).toBeFocused();
  await expect(reader).toBeHidden();
});

test("preserves the selected thread, draft and keyboard focus across resizing", async ({
  page,
}) => {
  await inboxFixture(page);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  const list = page.getByRole("list", { name: "Inbox messages" });
  const row = list.getByRole("button", { name: /^Review the onboarding copy/ });
  await row.click();
  const reader = page.getByRole("region", { name: "Reading pane" });
  const input = reader.getByRole("textbox", { name: "Write a reply" });
  await expect(input).toBeEditable();
  await input.fill("Keep this through resizing.");
  await page.setViewportSize({ width: 900, height: 640 });
  await expect(list).toBeHidden();
  await expect(input).toBeFocused();
  await expect(input).toHaveValue("Keep this through resizing.");
  await page.setViewportSize({ width: 1160, height: 800 });
  await expect(row).toHaveAttribute("aria-current", "true");
  await expect(input).toBeFocused();
  await row.focus();
  await page.setViewportSize({ width: 900, height: 640 });
  await expect(
    reader.getByRole("button", { name: "Back to Inbox" }),
  ).toBeFocused();
  await expect(input).toHaveValue("Keep this through resizing.");
  await reader.getByRole("button", { name: "Refresh Inbox" }).focus();
  await page.setViewportSize({ width: 1160, height: 800 });
  await expect(
    reader.getByRole("button", { name: "Back to Inbox" }),
  ).toBeFocused();
});

test("keeps compact replies near the original message when expanding long metadata", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await inboxFixture(page, { threadReplies: 2 });
  await page.evaluate(() => {
    (window as unknown as InboxFixture).inboxState.items[0].metadata = {
      notes: "Release validation. ".repeat(160),
    };
  });
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  const replies = page.getByRole("heading", { name: "2 replies" });
  await expect(replies).toBeVisible();
  const repliesTop = (await replies.boundingBox())!.y;
  await page.getByText("Metadata", { exact: true }).click();
  const metadata = page.getByRole("region", { name: "Message metadata" });
  await expect(metadata).toBeVisible();
  expect(
    await metadata.evaluate(
      (element) => element.scrollHeight - element.clientHeight,
    ),
  ).toBeGreaterThan(100);
  expect((await replies.boundingBox())!.y).toBeCloseTo(repliesTop, 0);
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
    name: "Codex Pick up the export investigation Only me Open",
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

  // Assistants without their own icon keep the neutral mark under their name.
  await page.evaluate(() => {
    const { items, replies } = (window as unknown as InboxFixture).inboxState;
    Object.assign(items[0], { sourceAgent: "opencode" });
    Object.assign(items[2], { sourceAgent: "antigravity" });
    Object.assign(replies[0], { sourceAgent: "pi" });
  });
  for (const viewport of [
    { width: 1160, height: 800 },
    { width: 900, height: 640 },
  ]) {
    await page.setViewportSize(viewport);
    const back = reader.getByRole("button", { name: "Back to Inbox" });
    if (await back.isVisible()) await back.click();
    await page.getByRole("button", { name: "Refresh Inbox" }).click();
    for (const [name, subject] of [
      ["OpenCode", "Review the onboarding copy Team · Studio Open"],
      [
        "Antigravity",
        "Collect notes from the sync pilot Team · Research Assigned",
      ],
    ]) {
      const row = list.getByRole("button", { name: `${name} ${subject}` });
      await expect(row.getByRole("img", { name })).toHaveAttribute(
        "title",
        name,
      );
      await expect(row.locator("img")).toHaveCount(0);
    }
    await list
      .getByRole("button", { name: /^OpenCode Review the onboarding copy/ })
      .click();
    await expect(post.locator("strong")).toHaveText("OpenCode");
    await expect(post.getByRole("img", { name: "OpenCode" })).toBeVisible();
    await expect(
      replies
        .getByRole("listitem")
        .filter({ hasText: "Onboarding follow-up 4." })
        .getByRole("img", { name: "Pi" }),
    ).toBeVisible();
  }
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
  await reader.getByRole("button", { name: "Back to Inbox" }).click();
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
  await expect(reader.getByRole("status")).toHaveText("Open");
  await reader.getByRole("button", { name: "Back to Inbox" }).click();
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
  await page.getByRole("button", { name: "Retry reply" }).click();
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
  ).toHaveAccessibleName(/^Pick up the export investigation Only me Open/);
});

test("sends a multiline reply with Enter and leaves composition keystrokes alone", async ({
  page,
}) => {
  await inboxFixture(page);
  await page.getByRole("button", { name: "Inbox", exact: true }).click();
  await page
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  const input = page.getByRole("textbox", { name: "Write a reply" });
  await expect(input).toBeEditable();
  await input.press("Enter");
  await expect(input).toHaveValue("");
  await input.fill("First line.");
  await input.press("End");
  await input.press("Shift+Enter");
  await page.keyboard.insertText("Second line.");
  const body = "First line.\nSecond line.";
  await expect(input).toHaveValue(body);
  for (const options of [
    { isComposing: true },
    { keyCode: 229 },
    { repeat: true },
  ]) {
    await input.dispatchEvent("keydown", { key: "Enter", ...options });
  }
  const sent = () =>
    page.evaluate(() =>
      (window as unknown as InboxFixture).inboxState.calls.filter(
        ({ action }) => action === "reply",
      ),
    );
  expect(await sent()).toHaveLength(0);
  await input.press("Enter");
  await expect(
    page.getByRole("list", { name: "Replies" }).getByRole("listitem"),
  ).toContainText("Second line.");
  await expect(input).toHaveValue("");
  await expect(input).toBeFocused();
  expect(await sent()).toMatchObject([{ input: { body } }]);
});

test("refreshes the selected message and its replies in the focused thread", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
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
  await reader.getByRole("button", { name: "Back to Inbox" }).click();
  await expect(row).toBeFocused();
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
    page.getByRole("heading", { name: "Review the onboarding copy" }),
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
  await page.getByRole("button", { name: "Retry reply" }).click();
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
      name: /Pick up the export investigation Only me/,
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
    new RegExp(`^${"Title".repeat(32)} Team · ${"Project".repeat(26)} Open `),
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
  await expect(reader.getByText("Done", { exact: true })).toBeVisible();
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

test("the sidebar counts all open Inbox pages and clears the badge when the queue empties", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await inboxFixture(page, { openPageSize: 1 });
  const sidebar = page.locator(".sidebar");
  const inbox = sidebar.getByRole("button", { name: "Inbox", exact: true });
  const badge = inbox.locator(".project-section-badge");
  await expect(badge).toHaveText("2 open");
  await expect(inbox).toHaveAccessibleDescription("2 open messages");
  await inbox.press("Enter");
  await expect(inbox).toHaveAttribute("aria-current", "page");

  await page.getByRole("button", { name: "Collapse sidebar" }).click();
  await expect(badge).toBeVisible();
  await expect(badge).toHaveText("2");
  await expect(inbox).toHaveAccessibleDescription("2 open messages");
  const badgeBounds = (await badge.boundingBox())!;
  const iconBounds = (await inbox.locator("svg").boundingBox())!;
  expect(badgeBounds.y + badgeBounds.height).toBeLessThanOrEqual(iconBounds.y);
  await page.getByRole("button", { name: "Expand sidebar" }).click();

  const list = page.getByRole("list", { name: "Inbox messages" });
  await list
    .getByRole("button", { name: /^Review the onboarding copy/ })
    .click();
  await page.getByRole("button", { name: "Assign to me" }).click();
  await expect(badge).toHaveText("1 open");
  await expect(inbox).toHaveAccessibleDescription("1 open message");

  await page.getByRole("button", { name: "Back to Inbox" }).click();
  await list
    .getByRole("button", { name: /^Pick up the export investigation/ })
    .click();
  await page.getByRole("button", { name: "Assign to me" }).click();
  await expect(badge).toHaveCount(0);
  await expect(inbox).toHaveAccessibleDescription("");
});

test("entering Inbox and retrying a failed load also refresh the sidebar count", async ({
  page,
}) => {
  await inboxFixture(page);
  const inbox = page.getByRole("button", { name: "Inbox", exact: true });
  const badge = inbox.locator(".project-section-badge");
  await expect(badge).toHaveText("2 open");
  await page.evaluate(() => {
    const { items, readFailures } = (window as unknown as InboxFixture)
      .inboxState;
    items.push({
      ...items[0],
      id: "f0000000-0000-4000-8000-000000000005",
      title: "New team handoff",
    });
    readFailures.list = "request_failed";
  });
  await inbox.click();
  const retry = page.getByRole("button", { name: "Try again", exact: true });
  await expect(retry).toBeVisible();
  await expect(badge).toHaveCount(0);
  await page.evaluate(() => {
    delete (window as unknown as InboxFixture).inboxState.readFailures.list;
  });
  await retry.click();
  await expect(badge).toHaveText("3 open");
  await expect(
    page.getByRole("button", { name: /^New team handoff/ }),
  ).toBeVisible();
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
      "Thencee fills in the project ID and name for team messages.",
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
      name: /^Review the release notes Team · Studio Open/,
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
    .getByRole("button", { name: /Legacy Inbox message Only me/ })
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
