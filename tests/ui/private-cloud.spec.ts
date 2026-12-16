import { expect, test, type Locator, type Page } from "./support/test.js";
import {
  resourceLibraryFixture,
  type LibraryWindow,
} from "./fixtures/resource-library.js";
import { pauseClockAhead } from "./fixtures/clock.js";

const sessionRow = (page: Page, title: string) =>
  page
    .getByRole("table")
    .locator("tbody tr")
    .filter({
      has: page.getByRole("button", { name: title, exact: true }),
    });

async function openSessionMenu(page: Page, title: string) {
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await sessionRow(page, title).click({
    button: "right",
    position: { x: 8, y: 8 },
  });
  await expect(page.getByRole("menu")).toBeVisible();
}

// The dialog's error takes the footer's full width above the buttons and shows
// all of its text.
async function expectReadable(alert: Locator) {
  await expect(alert).toBeInViewport();
  const layout = await alert.evaluate((element) => {
    const footer = element.parentElement!;
    const style = getComputedStyle(footer);
    return {
      clipped:
        element.scrollWidth > element.clientWidth ||
        element.scrollHeight > element.clientHeight,
      width: element.getBoundingClientRect().width,
      room:
        footer.clientWidth -
        parseFloat(style.paddingLeft) -
        parseFloat(style.paddingRight),
    };
  });
  expect(layout.clipped).toBe(false);
  expect(layout.width).toBeCloseTo(layout.room, 0);
}

test("review and save a session as Only me with an explicit tool choice", async ({
  page,
}) => {
  await page.clock.install();
  await resourceLibraryFixture(page, { privateCloud: true });
  await openSessionMenu(page, "Private session notes");
  const row = sessionRow(page, "Private session notes");
  await expect(row.getByLabel("On this Mac")).toBeVisible();
  await page
    .getByRole("menuitem", { name: "Save as Only me…", exact: true })
    .click();

  const dialog = page.getByRole("dialog", { name: "Save as Only me" });
  await expect(
    dialog.getByText("Your team can’t see it unless you share it."),
  ).toBeVisible();
  const tools = dialog.getByRole("switch", {
    name: "Include tool calls and results",
  });
  await expect(tools).not.toBeChecked();
  await expect(
    dialog.getByText("800 B before compression", { exact: false }),
  ).toBeVisible();
  await tools.check();
  await expect(
    dialog.getByText("2.4 KB before compression", { exact: false }),
  ).toBeVisible();
  await pauseClockAhead(page);
  await dialog
    .getByRole("button", { name: "Save as Only me", exact: true })
    .click();
  await expect(dialog).toBeHidden();
  await expect(row.getByLabel("Only me")).toBeVisible();

  const actions = await page.evaluate(
    () => (window as unknown as LibraryWindow).library.calls,
  );
  expect(
    actions.find((call) => call.args.action === "save-private-cloud")?.args
      .input,
  ).toMatchObject({
    snapshotHash: "with-tools",
    expectedRevision: 0,
    includeToolCalls: true,
  });
  expect(actions.some((call) => call.args.action === "share")).toBe(false);
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`saves OpenCode and Antigravity sessions without a tool choice at ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await resourceLibraryFixture(page, {
      privateCloud: true,
      openCodeSession: true,
      antigravitySession: true,
    });
    for (const [title, name] of [
      ["Private OpenCode session", "OpenCode"],
      ["Fixture conversation", "Antigravity"],
    ]) {
      const before = await page.evaluate(
        () => (window as unknown as LibraryWindow).library.calls.length,
      );
      await openSessionMenu(page, title);
      await page
        .getByRole("menuitem", { name: "Save as Only me…", exact: true })
        .click();

      const dialog = page.getByRole("dialog", { name: "Save as Only me" });
      await expect(
        dialog.getByText(
          `Copies don’t include tool calls from ${name} sessions.`,
        ),
      ).toBeVisible();
      await expect(dialog.getByRole("switch")).toHaveCount(0);
      const box = (await dialog.boundingBox())!;
      expect(box.x).toBeGreaterThanOrEqual(0);
      expect(box.y).toBeGreaterThanOrEqual(0);
      expect(box.x + box.width).toBeLessThanOrEqual(viewport.width);
      expect(box.y + box.height).toBeLessThanOrEqual(viewport.height);
      await dialog
        .getByRole("button", { name: "Save as Only me", exact: true })
        .click();
      await expect(dialog).toBeHidden();

      const calls = (
        await page.evaluate(
          () => (window as unknown as LibraryWindow).library.calls,
        )
      ).slice(before);
      expect(
        calls.some((call) => call.args.action === "cloud-session-preferences"),
      ).toBe(false);
      const sent = calls.filter((call) =>
        ["preview-private-cloud", "save-private-cloud"].includes(
          String(call.args.action),
        ),
      );
      expect(sent.map((call) => call.args.action)).toEqual([
        "preview-private-cloud",
        "save-private-cloud",
      ]);
      for (const call of sent)
        expect(call.args.input).toMatchObject({ includeToolCalls: false });
    }
  });
}

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`asks for a service update before saving an OpenCode session at ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await resourceLibraryFixture(page, {
      privateCloud: true,
      privateCloudOutdated: true,
      openCodeSession: true,
    });
    await openSessionMenu(page, "Private OpenCode session");
    await page
      .getByRole("menuitem", { name: "Save as Only me…", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Save as Only me" });
    const alert = dialog.getByRole("alert");
    await expect(alert).toHaveText(
      "This Thencee service doesn’t support Only me copies of OpenCode sessions yet. Update the service and try again.",
    );
    await expectReadable(alert);
    await expect(
      dialog.getByRole("button", { name: "Save as Only me", exact: true }),
    ).toBeDisabled();
    await expect(
      dialog.getByRole("button", { name: "Refresh preview" }),
    ).toBeEnabled();
    const calls = await page.evaluate(
      () => (window as unknown as LibraryWindow).library.calls,
    );
    expect(
      calls.some((call) => call.args.action === "save-private-cloud"),
    ).toBe(false);
  });

  test(`shows a failed save in full at ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await resourceLibraryFixture(page, {
      privateCloud: true,
      privateCloudSaveFails: true,
    });
    await openSessionMenu(page, "Private session notes");
    await page
      .getByRole("menuitem", { name: "Save as Only me…", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Save as Only me" });
    await dialog
      .getByRole("button", { name: "Save as Only me", exact: true })
      .click();
    const alert = dialog.getByRole("alert");
    await expect(alert).toHaveText(
      "This item changed. Review the updated copy before saving.",
    );
    await expectReadable(alert);
    await expect(
      dialog.getByRole("button", { name: "Refresh preview" }),
    ).toBeEnabled();
  });
}

test("Only me saving is unavailable on older services and on a teammate’s session", async ({
  page,
}) => {
  const save = page.getByRole("menuitem", {
    name: /Save as Only me|private copy/,
  });
  await resourceLibraryFixture(page);
  await openSessionMenu(page, "Private session notes");
  await expect(save).toHaveCount(0);
  await page.keyboard.press("Escape");

  await resourceLibraryFixture(page, {
    privateCloud: true,
    teammateSessionTitle: "Teammate session",
  });
  await openSessionMenu(page, "Teammate session");
  await expect(save).toHaveCount(0);
});

test("an item the team has offers a private copy", async ({ page }) => {
  await resourceLibraryFixture(page, { privateCloud: true });
  await openSessionMenu(page, "My shared session");
  await expect(
    page.getByRole("menuitem", { name: "Save as Only me…" }),
  ).toHaveCount(0);
  await page
    .getByRole("menuitem", { name: "Save a private copy…", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Save a private copy" });
  await expect(
    dialog.getByText("The team’s item stays as it is."),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Save a private copy", exact: true }),
  ).toBeEnabled();
});

test("a project with Only me saving turned off explains why saving is unavailable", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    privateCloud: true,
    privateSaving: false,
  });
  await openSessionMenu(page, "Private session notes");
  const save = page.getByRole("menuitem", { name: "Save as Only me…" });
  await expect(save).toBeDisabled();
  await expect(save).toHaveAttribute(
    "title",
    "The Owner turned off Only me saves for this project",
  );
});

test("a category the project shares automatically can still be saved as Only me", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    privateCloud: true,
    automaticSessions: true,
  });
  await openSessionMenu(page, "Private session notes");
  const save = page.getByRole("menuitem", { name: "Save as Only me…" });
  await expect(save).toBeEnabled();
  await expect(save).not.toHaveAttribute("title");
  await page.keyboard.press("Escape");
  await openSessionMenu(page, "My shared session");
  await expect(
    page.getByRole("menuitem", { name: "Save a private copy…", exact: true }),
  ).toBeEnabled();
});

test("team session previews are compact by default on a compatible service", async ({
  page,
}) => {
  await resourceLibraryFixture(page, { teamCompactSessions: true });
  await openSessionMenu(page, "Private session notes");
  await page
    .getByRole("menuitem", { name: "Share with team…", exact: true })
    .click();
  const dialog = page.getByRole("dialog");
  await expect(
    dialog.getByText(/read this compressed conversation/),
  ).toBeVisible();
  await expect(dialog.getByText(/project-relative file paths/)).toHaveCount(0);
  const tools = dialog.getByRole("switch", {
    name: "Include tool calls and results",
  });
  await expect(tools).not.toBeChecked();
  await tools.check();
  await expect
    .poll(async () =>
      (
        await page.evaluate(
          () => (window as unknown as LibraryWindow).library.calls,
        )
      )
        .filter((call) => call.args.action === "preview-share")
        .map((call) => call.args.input),
    )
    .toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          compactSession: true,
          includeToolCalls: false,
        }),
        expect.objectContaining({
          compactSession: true,
          includeToolCalls: true,
        }),
      ]),
    );
});

test("selected team sharing discloses file paths before submitting the frozen preview", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    teamCompactSessions: true,
    teamSessionFiles: true,
  });
  await openSessionMenu(page, "Private session notes");
  await page.getByRole("menuitem", { name: "Share with team…" }).click();
  const dialog = page.getByRole("dialog", { name: "Share with team" });
  await expect(dialog.getByText(/project-relative file paths/)).toBeVisible();
  const shares = () =>
    page.evaluate(() =>
      (window as unknown as LibraryWindow).library.calls.filter(
        (call) => call.args.action === "share",
      ),
    );
  expect(await shares()).toHaveLength(0);
  await dialog.getByRole("button", { name: "Share with team" }).click();
  await expect
    .poll(shares)
    .toMatchObject([{ args: { input: { previewToken: "team-no-tools" } } }]);
});

test("a live full Pi preview requires disclosure even with cached compact support", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    teamCompactSessions: true,
    compactTeamPreviewDisabled: true,
    piSession: true,
  });
  await openSessionMenu(page, "Private Pi session");
  await page.getByRole("menuitem", { name: "Share with team…" }).click();
  const dialog = page.getByRole("dialog", { name: "Share with team" });
  const confirm = dialog.getByRole("checkbox", {
    name: "Include the complete Pi session",
  });
  const upload = dialog.getByRole("button", { name: "Share with team" });
  await expect(confirm).toBeVisible();
  await expect(upload).toBeDisabled();
  await expect(dialog.getByRole("switch")).toHaveCount(0);
  await confirm.check();
  await upload.click();
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          (window as unknown as LibraryWindow).library.calls.find(
            (call) => call.args.action === "share",
          )?.args.input,
      ),
    )
    .toMatchObject({ acknowledgedPiPreviewToken: "full-pi-session" });
});

test("a save refused because saving was turned off explains it and stops", async ({
  page,
}) => {
  await resourceLibraryFixture(page, {
    privateCloud: true,
    savingTurnedOff: true,
  });
  await openSessionMenu(page, "Private session notes");
  await page
    .getByRole("menuitem", { name: "Save as Only me…", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Save as Only me" });
  const save = dialog.getByRole("button", {
    name: "Save as Only me",
    exact: true,
  });
  await save.click();
  await expect(
    dialog.getByText("The Owner turned off Only me saves for this project."),
  ).toBeVisible();
  await expect(save).toBeDisabled();
  await expect(
    dialog.getByRole("button", { name: "Refresh preview" }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");
  await openSessionMenu(page, "Private session notes");
  await expect(
    page.getByRole("menuitem", { name: "Save as Only me…" }),
  ).toBeDisabled();
});
