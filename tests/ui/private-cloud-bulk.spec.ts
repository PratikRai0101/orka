import { expect, test } from "./support/test.js";
import { settingsCalls, settingsFixture } from "./fixtures/settings.js";

test("the automatic Only me notice waits for a choice and Settings keeps the opt-out", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    openSettings: false,
    privateCloudBulk: true,
    automaticCapture: { enabled: true, noticed: false },
  });
  const notice = page.getByRole("dialog", {
    name: "Save Only me items automatically",
  });
  await expect(notice).toBeVisible();
  expect(
    (await settingsCalls(page)).some(
      ({ args }) => args?.action === "set-private-capture",
    ),
  ).toBe(false);
  await notice.getByRole("button", { name: "Keep off" }).click();
  await expect(notice).toHaveCount(0);
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const toggle = settings.getByRole("switch", {
    name: "Save Only me items automatically",
  });
  await expect(toggle).not.toBeChecked();
  await toggle.check();
  await expect(toggle).toBeChecked();
  const writes = (await settingsCalls(page))
    .filter(({ args }) => args?.action === "set-private-capture")
    .map(({ args }) => args.input);
  expect(writes).toEqual([
    { captureItems: false, noticeSeen: true },
    { captureItems: true },
  ]);
});

test("private bulk save requires confirmation and can pause MCP reads", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { privateCloudBulk: true });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  await expect(
    settings.getByRole("heading", { name: "Connections", exact: true }),
  ).toBeVisible();
  const cloud = settings.getByRole("region", { name: "Only me items" });
  const bulk = cloud.getByRole("switch", { name: "Save all as Only me" });
  const access = cloud.getByRole("switch", {
    name: "Allow read-only access via MCP",
  });
  await expect(bulk).not.toBeChecked();
  await expect(access).toHaveCount(0);
  await bulk.check();
  await expect(access).toBeChecked();
  await access.uncheck();
  await expect(access).not.toBeChecked();
  const beforeSave = await settingsCalls(page);
  expect(beforeSave).toContainEqual(
    expect.objectContaining({
      command: "settings_command",
      args: expect.objectContaining({
        action: "set-private-mcp-access",
        input: { allowMcpRead: false },
      }),
    }),
  );
  expect(
    beforeSave.some(({ args }) => args?.action === "save-all-private-cloud"),
  ).toBe(false);
  await cloud.getByRole("button", { name: "Save all", exact: true }).click();
  await expect(cloud.getByRole("status")).toHaveText(
    "3 saved · 2 skipped · 0 could not be saved",
  );
  const rowEdges = await cloud.locator(".settings-row").evaluateAll((rows) =>
    rows.map((row) => ({
      left: row.firstElementChild!.getBoundingClientRect().left,
      right: row.lastElementChild!.getBoundingClientRect().right,
    })),
  );
  expect(rowEdges).toEqual([rowEdges[0], rowEdges[0], rowEdges[0]]);
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`Save all says why it skipped OpenCode and Antigravity sessions at ${viewport.width}x${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    const reason =
      "This Thencee service doesn’t support Only me copies of Antigravity or OpenCode sessions yet. Update the service and try again.";
    const settings = await settingsFixture(page, {
      privateCloudBulk: true,
      privateCloudServiceUpdate: reason,
    });
    await settings
      .getByRole("button", { name: "Connections", exact: true })
      .click();
    const cloud = settings.getByRole("region", { name: "Only me items" });
    await cloud.getByRole("switch", { name: "Save all as Only me" }).check();
    await cloud.getByRole("button", { name: "Save all", exact: true }).click();
    const status = cloud.getByRole("status");
    await expect(status).toHaveText([
      "3 saved · 2 skipped · 0 could not be saved",
      reason,
    ]);
    await expect(status.last()).toBeInViewport();
    const fits = await status
      .last()
      .evaluate((node) => node.scrollWidth <= node.clientWidth + 1);
    expect(fits).toBe(true);
  });
}

test("older services do not show Only me bulk settings", async ({ page }) => {
  const settings = await settingsFixture(page, { olderService: true });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  await expect(
    settings.getByRole("region", { name: "Only me items" }),
  ).toHaveCount(0);
});

test("the Owner turns Only me saving off for a project in Permissions", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { oneSpace: true });
  await settings
    .getByRole("button", { name: "Permissions", exact: true })
    .click();
  const allow = settings.getByRole("switch", { name: "Allow Only me saves" });
  await expect(allow).toBeChecked();
  await expect(allow).toHaveAccessibleDescription(
    /Turning this off stops new saves\. Saved items stay with their authors\./,
  );
  await allow.uncheck();
  await expect(allow).not.toBeChecked();
  expect(await settingsCalls(page)).toContainEqual(
    expect.objectContaining({
      command: "governance_command",
      args: {
        action: "private-saving",
        input: { projectId: "one", enabled: false },
      },
    }),
  );
});

test("only the Owner can change Only me saving, and older services do not offer it", async ({
  page,
}) => {
  const allow = page.getByRole("switch", { name: "Allow Only me saves" });
  const member = await settingsFixture(page, {
    oneSpace: true,
    role: "member",
  });
  await member
    .getByRole("button", { name: "Permissions", exact: true })
    .click();
  await expect(allow).toBeChecked();
  await expect(allow).toBeDisabled();
  await expect(allow).toHaveAccessibleDescription(
    /Only the project Owner can change this\./,
  );

  const older = await settingsFixture(page);
  await older.getByRole("button", { name: "Permissions", exact: true }).click();
  await expect(
    older.getByRole("region", { name: "Member permissions" }),
  ).toBeVisible();
  await expect(allow).toHaveCount(0);
});

test("a refused Only me saving change reads in plain words", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    oneSpace: true,
    refusePrivateSaving: true,
  });
  await settings
    .getByRole("button", { name: "Permissions", exact: true })
    .click();
  const allow = settings.getByRole("switch", { name: "Allow Only me saves" });
  await allow.click();
  await expect(settings.getByRole("alert")).toHaveText(
    "Only the project Owner can change Only me saving",
  );
  await expect(allow).toBeChecked();
});
