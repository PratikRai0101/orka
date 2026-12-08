import { expect, test, type Page } from "./support/test.js";
import {
  resourceLibraryFixture,
  type LibraryWindow,
} from "./fixtures/resource-library.js";

async function openSessionMenu(page: Page, title: string) {
  await page.getByRole("button", { name: /^Sessions/ }).click();
  const row = page
    .getByRole("table")
    .locator("tbody tr")
    .filter({
      has: page.getByRole("button", { name: title, exact: true }),
    });
  await row.click({ button: "right", position: { x: 8, y: 8 } });
  await expect(page.getByRole("menu")).toBeVisible();
}

test("review and save a Private Cloud session with an explicit tool choice", async ({
  page,
}) => {
  await resourceLibraryFixture(page, { privateCloud: true });
  await openSessionMenu(page, "Private session notes");
  await page
    .getByRole("menuitem", { name: "Save to Private Cloud…", exact: true })
    .click();

  const dialog = page.getByRole("dialog", { name: "Save to Private Cloud" });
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
  await dialog
    .getByRole("button", { name: "Save to Private Cloud", exact: true })
    .click();
  await expect(dialog).toBeHidden();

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

test("Private Cloud is unavailable on older services and on a teammate’s session", async ({
  page,
}) => {
  await resourceLibraryFixture(page);
  await openSessionMenu(page, "Private session notes");
  await expect(
    page.getByRole("menuitem", { name: "Save to Private Cloud…" }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");

  await resourceLibraryFixture(page, {
    privateCloud: true,
    teammateSessionTitle: "Teammate session",
  });
  await openSessionMenu(page, "Teammate session");
  await expect(
    page.getByRole("menuitem", { name: "Save to Private Cloud…" }),
  ).toHaveCount(0);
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
