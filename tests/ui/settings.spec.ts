import { test, expect, type Locator, type Page } from "./support/test.js";
import { writeFile } from "node:fs/promises";
import { AxeBuilder } from "@axe-core/playwright";
import { settingsFixture, settingsCalls } from "./fixtures/settings.js";
import { settled } from "./fixtures/preview-card.js";
const button = (scope: Locator, name: string) =>
  scope.getByRole("button", { name, exact: true });
const usageSignals = async (page: Page): Promise<string[]> =>
  (await settingsCalls(page))
    .filter((call) => call.command === "record_desktop_usage")
    .flatMap((call) => call.args.events);
const settingsSaveCount = async (page: Page) =>
  (await usageSignals(page)).filter(
    (signal) =>
      signal.startsWith("settings_sync_interval_changed:") ||
      signal === "settings_profile_saved" ||
      signal === "permissions_policy_saved",
  ).length;
async function choose(scope: Locator, label: string, value: string) {
  await scope.getByRole("combobox", { name: label, exact: true }).click();
  await scope.page().getByRole("option", { name: value, exact: true }).click();
}

test("opening Settings starts on Profile each time", async ({ page }) => {
  const settings = await settingsFixture(page, { openSettings: false });
  const entry = page.getByRole("button", { name: "Settings", exact: true });
  await entry.click();
  await expect(button(settings, "Profile")).toHaveAttribute(
    "aria-current",
    "page",
  );
  await expect(
    settings.getByRole("textbox", { name: "Display name" }),
  ).toHaveValue("Morgan Taylor");
  await button(settings, "General").click();
  await expect(button(settings, "General")).toHaveAttribute(
    "aria-current",
    "page",
  );
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await entry.click();
  await expect(button(settings, "Profile")).toHaveAttribute(
    "aria-current",
    "page",
  );
});

test("all ten destinations and no-project account and Mac settings stay usable", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { noProjects: true });
  await expect(
    settings
      .getByRole("navigation", { name: "Settings sections" })
      .getByRole("button"),
  ).toHaveCount(10);
  await expect(button(settings, "General")).toBeDisabled();
  await expect(button(settings, "Projects")).toBeEnabled();
  await button(settings, "Projects").click();
  await expect(
    settings.getByRole("heading", { name: "Projects", exact: true }),
  ).toBeVisible();
  await button(settings, "Profile").click();
  await expect(
    settings.getByRole("textbox", { name: "Display name", exact: true }),
  ).toHaveValue("Morgan Taylor");
  await expect(
    settings.getByRole("textbox", { name: "Email", exact: true }),
  ).not.toBeEditable();
  await button(settings, "Devices").click();
  await expect(
    settings.getByRole("list").getByText("This Mac", { exact: true }),
  ).toBeVisible();
  await button(settings, "Sync & startup").click();
  await expect(button(settings, "15 min")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
});

test("reports every committed settings change, including two in the same visit", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { failBackground: true });
  await expect
    .poll(() => usageSignals(page))
    .toContain("settings_section_viewed:general");
  await button(settings, "Sync & startup").click();
  await settings.getByRole("switch", { name: "Background sync" }).uncheck();
  await button(settings, "Save changes").click();
  await expect(settings.getByRole("alert")).toContainText(
    "Couldn’t change startup",
  );

  await button(settings, "Members").click();
  await page.getByRole("button", { name: "Discard", exact: true }).click();
  await expect
    .poll(() => usageSignals(page))
    .toContain("settings_section_viewed:members");
  expect(await settingsSaveCount(page)).toBe(0);

  await button(settings, "Sync & startup").click();
  await button(settings, "5 min").click();
  await button(settings, "Save changes").click();
  await expect(settings.getByRole("status")).toContainText(
    "Sync preferences saved.",
  );
  await expect.poll(() => settingsSaveCount(page)).toBe(1);

  await button(settings, "1 min").click();
  await button(settings, "Save changes").click();
  await expect(button(settings, "Save changes")).toBeDisabled();
  const screenCount = (await usageSignals(page)).filter((event) =>
    event.includes("_viewed"),
  ).length;
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await expect
    .poll(
      async () =>
        (await usageSignals(page)).filter((event) => event.includes("_viewed"))
          .length,
    )
    .toBeGreaterThan(screenCount);
  expect(await settingsSaveCount(page)).toBe(2);

  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settings
    .getByRole("textbox", { name: "Display name", exact: true })
    .fill("Changed in this visit");
  await button(settings, "Save profile").click();
  await expect(
    settings.getByText("Profile saved.", { exact: true }),
  ).toBeVisible();
  await expect.poll(() => settingsSaveCount(page)).toBe(3);
  const events = await usageSignals(page);
  expect(events).toContain("settings_sync_interval_changed:15:5");
  expect(events).toContain("settings_sync_interval_changed:5:1");
  expect(events).toContain("settings_save_failed:background_sync");
  expect(events.join(" ")).not.toContain("Changed in this visit");
});

test("reports an acknowledged save when the workspace refresh fails", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    failSnapshotAfterConfigure: true,
  });
  await button(settings, "Sync & startup").click();
  await button(settings, "5 min").click();
  await button(settings, "Save changes").click();
  await expect(settings.getByRole("alert")).toContainText(
    "Workspace refresh unavailable",
  );
  await expect.poll(() => settingsSaveCount(page)).toBe(1);
});

test("profile edits persist, empty name fails safely, and email is read-only", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Profile").click();
  const name = settings.getByRole("textbox", {
    name: "Display name",
    exact: true,
  });
  await name.fill("");
  await button(settings, "Save profile").click();
  await expect(settings.getByRole("alert")).toContainText("Enter a name");
  await name.fill("Morgan Updated");
  await settings
    .getByRole("textbox", { name: "Job role", exact: true })
    .fill("Admin");
  await button(settings, "Save profile").click();
  await expect(settings.getByText("Profile saved.")).toBeVisible();
  await expect(button(settings, "Save profile")).toBeDisabled();
  await button(settings, "Devices").click();
  await button(settings, "Profile").click();
  await expect(name).toHaveValue("Morgan Updated");
  expect(
    await page.evaluate(() => (window as any).settingsState.projects[0].role),
  ).toBe("owner");
});

test("avatar cancellation and corrupt or oversized uploads retain the previous profile", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Profile").click();
  const upload = settings.getByLabel("Upload profile photo");
  await upload.setInputFiles([]);
  await expect(button(settings, "Save profile")).toBeDisabled();
  await upload.setInputFiles({
    name: "corrupt.png",
    mimeType: "image/png",
    buffer: Buffer.from("not an image"),
  });
  await expect(settings.getByRole("alert")).toContainText("Couldn’t open");
  await upload.setInputFiles({
    name: "huge.png",
    mimeType: "image/png",
    buffer: Buffer.alloc(10 * 1024 * 1024 + 1),
  });
  await expect(settings.getByRole("alert")).toContainText("smaller than 10 MB");
  await upload.setInputFiles({
    name: "photo.png",
    mimeType: "image/png",
    buffer: Buffer.from(
      "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mP8/x8AAwMCAO+a3ioAAAAASUVORK5CYII=",
      "base64",
    ),
  });
  await expect(button(settings, "Save profile")).toBeEnabled();
  await button(settings, "Save profile").click();
  await expect(
    settings.getByText("Profile saved.", { exact: true }),
  ).toBeVisible();
  const saved = (await settingsCalls(page)).find(
    (call) => call.args.action === "save-settings-profile",
  );
  expect(saved?.args.input.avatarData).toMatch(/^data:image\/png;base64,/);
});

test("General saves a sharing dropdown immediately and keeps the project name draft", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { sharingDelay: 500 });
  const name = settings.getByRole("textbox", {
    name: "Project name",
    exact: true,
  });
  const save = button(settings, "Save changes");
  const skills = settings.getByRole("combobox", { name: "Skills sharing" });
  await expect(name).toHaveAccessibleDescription(
    "Changes rename this project for everyone.",
  );
  await name.fill("Renamed workspace");
  await skills.focus();
  await page.keyboard.press("Space");
  await page.keyboard.press("ArrowDown");
  await expect(
    page.getByRole("option", { name: "Only when asked" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(settings.getByText("Saving sharing choice…")).toBeVisible();
  await expect(save).toBeDisabled();
  await expect(settings.getByText("Sharing choice saved.")).toBeVisible();
  await expect(skills).toBeFocused();
  await expect(skills).toContainText("Only when asked");
  await expect(name).toHaveValue("Renamed workspace");
  await expect(save).toBeEnabled();
  expect(
    (await settingsCalls(page))
      .filter((call) => call.command === "project_command")
      .map((call) => call.args),
  ).toContainEqual({
    action: "sharing-kind",
    input: { projectId: "one", kind: "skill", enabled: false },
  });
  expect(
    (await settingsCalls(page)).some((call) => call.args.action === "rename"),
  ).toBe(false);
  await save.click();
  await expect(settings.getByText("Changes saved.")).toBeVisible();
  await button(settings, "Profile").click();
  await button(settings, "General").click();
  await expect(skills).toContainText("Only when asked");
  await expect(name).toHaveValue("Renamed workspace");
  await expect(save).toBeDisabled();
});

test("a quick keyboard sharing save closes the dropdown and restores focus", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  const skills = settings.getByRole("combobox", { name: "Skills sharing" });
  await skills.focus();
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("option", { name: "Share automatically" }),
  ).toBeFocused();
  await page.keyboard.press("ArrowDown");
  await expect(
    page.getByRole("option", { name: "Only when asked" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("listbox")).toHaveCount(0);
  await expect(settings.getByText("Sharing choice saved.")).toBeVisible();
  await expect(skills).toBeFocused();
});

test("a failed sharing autosave shows the saved mode and can retry the exact change", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { failSharing: true });
  const sessions = settings.getByRole("combobox", { name: "Sessions sharing" });
  await expect(sessions).toContainText("Only when asked");
  await choose(settings, "Sessions sharing", "Share automatically");
  await expect(settings.getByRole("alert")).toContainText("Sync is busy.");
  await expect(sessions).toContainText("Only when asked");
  await expect(button(settings, "Save changes")).toBeDisabled();
  await button(settings, "Retry sharing change").click();
  await expect(settings.getByText("Sharing choice saved.")).toBeVisible();
  await expect(sessions).toContainText("Share automatically");
  expect(
    (await settingsCalls(page))
      .filter((call) => call.args.action === "sharing-kind")
      .map((call) => call.args.input),
  ).toEqual([
    { projectId: "one", kind: "session", enabled: true },
    { projectId: "one", kind: "session", enabled: true },
  ]);
});

test("an acknowledged sharing save stays visible while the workspace refresh fails", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    failSnapshotAfterSharing: true,
  });
  await choose(settings, "Skills sharing", "Only when asked");
  await expect(settings.getByText("Sharing choice saved.")).toBeVisible();
  await expect(
    settings.getByRole("combobox", { name: "Skills sharing" }),
  ).toContainText("Only when asked");
  await expect(button(settings, "Retry sharing change")).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await button(settings, "General").click();
  await expect(
    settings.getByRole("combobox", { name: "Skills sharing" }),
  ).toContainText("Only when asked");
});

test("source picker cancellation and disconnect confirmation preserve unrelated drafts", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    cancelPicker: true,
    folderState: "reconnect",
  });
  const name = settings.getByRole("textbox", {
    name: "Project name",
    exact: true,
  });
  await name.fill("Draft name");
  await button(settings, "Reconnect orka folder").click();
  const relink = page.getByRole("dialog", { name: "Relink orka" });
  await button(relink, "Browse folders").click();
  await expect(button(relink, "Relink folder")).toBeDisabled();
  await button(relink, "Cancel").click();
  await expect(name).toHaveValue("Draft name");
  const picker = (await settingsCalls(page)).find(
    (call) => call.command === "plugin:dialog|open",
  );
  expect(picker?.args.options).toMatchObject({
    directory: true,
    multiple: false,
    defaultPath: "/Projects/orka",
  });
  await button(settings, "Options for orka").click();
  await page
    .getByRole("menuitem", {
      name: "Disconnect folder on this Mac",
      exact: true,
    })
    .click();
  await page
    .getByRole("dialog", { name: "Disconnect folder?" })
    .getByRole("button", { name: "Stay", exact: true })
    .click();
  expect(
    (await settingsCalls(page)).some(
      (call) => call.command === "disconnect_project_source",
    ),
  ).toBe(false);
  await expect(button(settings, "Save changes")).toBeEnabled();
});

test("Codex folder trust and Thencee hook approval are separate actions", async ({
  page,
}, info) => {
  const settings = await settingsFixture(page, {
    sourceRows: [
      {
        id: "app",
        name: "app",
        path: "/Projects/app",
        folderState: "connected",
      },
      {
        id: "api",
        name: "api",
        path: "/Projects/api",
        folderState: "connected",
      },
      {
        id: "docs",
        name: "docs",
        path: "/Projects/docs",
        folderState: "connected",
      },
      { id: "ok", name: "ok", path: "/Projects/ok", folderState: "connected" },
    ],
    codexTrust: {
      folders: [
        { sourceId: "app", path: "/Projects/app", state: "folder-not-trusted" },
        { sourceId: "api", path: "/Projects/api", state: "hooks-changed" },
        { sourceId: "docs", path: "/Projects/docs", state: "folder-untrusted" },
        { sourceId: "ok", path: "/Projects/ok", state: "trusted" },
      ],
    },
  });
  await expect(
    settings.getByText(/Codex isn’t loading Thencee in app/),
  ).toBeVisible();
  await expect(
    settings.getByText(/Thencee changed since Codex last approved it in api/),
  ).toBeVisible();
  await expect(
    settings.getByText(/docs is marked untrusted in Codex/),
  ).toBeVisible();
  await expect(settings.getByText(/in ok/)).toHaveCount(0);
  await expect(button(settings, "Open in Codex for docs")).toHaveCount(0);
  await expect(button(settings, "Approve Thencee hooks in app")).toHaveCount(0);
  expect(
    (await settingsCalls(page)).some(
      (call) => call.args?.action === "approve-codex-hooks",
    ),
  ).toBe(false);
  for (const width of [1160, 900]) {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await settings
      .getByText(/Codex isn’t loading Thencee in app/)
      .scrollIntoViewIfNeeded();
    await page
      .locator(".settings-codex-trust")
      .screenshot({ path: info.outputPath(`codex-trust-${width}.png`) });
  }
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args?.action === "codex-trust",
    ),
  ).toHaveLength(1);
  await button(settings, "Open in Codex for app").focus();
  await page.keyboard.press("Enter");
  await expect
    .poll(async () =>
      (await settingsCalls(page))
        .filter((call) => call.args?.action === "open-codex-source")
        .map((call) => call.args.input),
    )
    .toEqual([
      { projectId: "one", sourceId: "app", folderToken: "snapshot:app" },
    ]);
  await expect(button(settings, "Open in Codex for app")).toBeEnabled();
  await expect(button(settings, "Approve Thencee hooks in app")).toHaveCount(0);
  await page.evaluate(() => {
    (window as any).settingsControls.codexTrust.folders[0].state =
      "hooks-not-approved";
    window.dispatchEvent(new Event("focus"));
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await button(settings, "Approve Thencee hooks in app").click();
  await expect(
    page.getByText("Codex will load Thencee in app from its next session"),
  ).toBeVisible();
  await expect(
    settings.getByText(/Codex isn’t loading Thencee in app/),
  ).toHaveCount(0);
  await expect(button(settings, "Approve Thencee hooks in api")).toBeEnabled();
  const approvals = (await settingsCalls(page)).filter(
    (call) => call.args?.action === "approve-codex-hooks",
  );
  expect(approvals.map((call) => call.args.input)).toEqual([
    { projectId: "one", sourceId: "app", folderToken: "snapshot:app" },
  ]);
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args?.action === "codex-trust",
    ),
  ).toHaveLength(3);
});

test("a stale Thencee hook approval returns to the Codex folder trust step", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [
      {
        id: "app",
        name: "app",
        path: "/Projects/app",
        folderState: "connected",
      },
    ],
    codexTrust: {
      folders: [
        { sourceId: "app", path: "/Projects/app", state: "hooks-not-approved" },
      ],
      approvalResult: "folder-not-trusted",
    },
  });
  await button(settings, "Approve Thencee hooks in app").click();
  await expect(button(settings, "Open in Codex for app")).toBeEnabled();
  await expect(settings.getByRole("alert")).toHaveCount(0);
  await expect(page.getByText(/Codex will load Thencee/)).toHaveCount(0);
});

test("a failed hook approval keeps the notice and shows the reason", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [
      {
        id: "app",
        name: "app",
        path: "/Projects/app",
        folderState: "connected",
      },
    ],
    codexTrust: {
      folders: [
        { sourceId: "app", path: "/Projects/app", state: "hooks-not-approved" },
      ],
      approvalError:
        "Codex settings changed while Thencee was saving. Try again.",
    },
  });
  await button(settings, "Approve Thencee hooks in app").click();
  await expect(settings.getByRole("alert")).toContainText(
    "Codex settings changed while Thencee was saving",
  );
  await expect(button(settings, "Approve Thencee hooks in app")).toBeEnabled();
});

test("a Codex-wide hooks setting is explained once with no trust button", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [
      {
        id: "app",
        name: "app",
        path: "/Projects/app",
        folderState: "connected",
      },
      {
        id: "api",
        name: "api",
        path: "/Projects/api",
        folderState: "connected",
      },
    ],
    codexTrust: {
      folders: [
        { sourceId: "app", path: "/Projects/app", state: "hooks-disabled" },
        { sourceId: "api", path: "/Projects/api", state: "hooks-disabled" },
      ],
    },
  });
  await expect(settings.getByText(/Hooks are turned off in Codex/)).toHaveCount(
    1,
  );
  await expect(
    settings.getByRole("button", {
      name: /^(Open in Codex|Approve Thencee hooks)/,
    }),
  ).toHaveCount(0);
});

test("queued writes block disconnect while reconnect remains usable", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    queued: true,
    folderState: "reconnect",
  });
  await button(settings, "Options for orka").click();
  await expect(
    page.getByRole("menuitem", {
      name: "Disconnect folder on this Mac",
      exact: true,
    }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(button(settings, "Reconnect orka folder")).toBeEnabled();
  expect(
    (await settingsCalls(page)).some(
      (call) => call.command === "disconnect_project_source",
    ),
  ).toBe(false);
});

test("only a folder's own unsent changes block disconnecting it", async ({
  page,
}, info) => {
  const settings = await settingsFixture(page, {
    queued: true,
    sourceRows: [
      {
        id: "api",
        name: "api",
        path: "/Projects/api",
        folderState: "connected",
        queuedChanges: 2,
      },
      {
        id: "web",
        name: "web",
        path: "/Projects/web",
        folderState: "connected",
        queuedChanges: 0,
      },
    ],
  });
  const disconnect = () =>
    page.getByRole("menuitem", {
      name: "Disconnect folder on this Mac",
      exact: true,
    });
  await button(settings, "Options for api").click();
  await expect(disconnect()).toBeDisabled();
  await page.keyboard.press("Escape");
  await button(settings, "Options for web").click();
  await expect(disconnect()).toBeEnabled();

  await expect(
    settings.getByText(
      "Folders with unsent changes can be disconnected once they sync.",
    ),
  ).toBeVisible();
  await disconnect().click();
  const confirmation = page.getByRole("dialog", { name: "Disconnect folder?" });
  await expect(confirmation).toBeVisible();
  await page.screenshot({
    path: info.outputPath("disconnect-clean-folder.png"),
    animations: "disabled",
  });
  const confirm = button(confirmation, "Disconnect folder");
  await expect(confirm).toBeEnabled();
  await confirm.click();
  await expect(confirmation).toBeHidden();
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.command === "disconnect_project_source",
    ),
  ).toEqual([
    {
      command: "disconnect_project_source",
      args: { id: "one", sourceId: "web" },
    },
  ]);
});

test("a new folder shows its first-sync wait and a non-Git hint", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    sourceRows: [
      {
        id: "notes",
        name: "notes",
        path: "/Users/alex/Downloads/notes",
        folderState: "connected",
        gitRepository: false,
        syncStartsAt: new Date(Date.now() + 150_000).toISOString(),
      },
      {
        id: "api",
        name: "api",
        path: "/Projects/api",
        folderState: "connected",
        gitRepository: true,
      },
    ],
  });
  await expect(settings.getByText("Not a Git repository")).toHaveCount(1);
  const start = button(settings, "Start syncing notes now");
  await expect(start).toHaveText("Starts in 3 min · Sync now");
  await start.click();
  expect(
    (await settingsCalls(page)).some(
      (call) => call.command === "start_source_sync",
    ),
  ).toBe(true);
  await expect(button(settings, "Start syncing api now")).toHaveCount(0);
});

test("folder recovery states expose paths in name tooltips and reconnect the selected source", async ({
  page,
}, info) => {
  const connected =
    "orka-with-a-long-folder-name-that-must-still-fit-in-the-compact-row";
  const settings = await settingsFixture(page, {
    sourceRows: [
      {
        id: "connected",
        name: connected,
        path: "/Projects/orka",
        folderState: "connected",
      },
      {
        id: "missing",
        name: "orka-website",
        path: "/Moved/orka-website",
        folderState: "reconnect",
      },
      {
        id: "locate",
        name: "documentation",
        path: null,
        folderState: "locate",
      },
    ],
  });
  const folders = settings.getByRole("region", { name: "Source folders" });
  await expect(folders.getByText(connected, { exact: true })).toHaveAttribute(
    "title",
    "/Projects/orka",
  );
  await expect(
    folders.getByText("orka-website", { exact: true }),
  ).toHaveAttribute("title", "/Moved/orka-website");
  await expect(
    folders.getByText("/Projects/orka", { exact: true }),
  ).toHaveCount(0);
  await expect(
    folders.getByRole("button", {
      name: `Reconnect ${connected} folder`,
      exact: true,
    }),
  ).toHaveCount(0);
  await expect(button(folders, "Reconnect orka-website folder")).toBeEnabled();
  await expect(
    button(folders, "Locate Folder for documentation"),
  ).toBeEnabled();
  await expect(folders.locator(".settings-add-folder-row")).toHaveCSS(
    "border-top-width",
    "1px",
  );
  await button(folders, "Options for documentation").click();
  await expect(
    page.getByRole("menuitem", {
      name: "Disconnect folder on this Mac",
      exact: true,
    }),
  ).toBeDisabled();
  await page.keyboard.press("Escape");
  for (const width of [1160, 900]) {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await folders.scrollIntoViewIfNeeded();
    await page.screenshot({
      path: info.outputPath(`folder-states-${width}.png`),
    });
  }
  await button(folders, "Reconnect orka-website folder").click();
  const reconnect = page.getByRole("dialog", { name: "Relink orka-website" });
  await button(reconnect, "Browse folders").click();
  await button(reconnect, "Relink folder").click();
  await expect(button(folders, "Reconnect orka-website folder")).toHaveCount(0);
  await button(folders, "Locate Folder for documentation").click();
  const locate = page.getByRole("dialog", { name: "Relink documentation" });
  await button(locate, "Browse folders").click();
  await button(locate, "Relink folder").click();
  await button(folders, "Options for documentation").click();
  await expect(
    page.getByRole("menuitem", {
      name: "Disconnect folder on this Mac",
      exact: true,
    }),
  ).toBeEnabled();
  await page.keyboard.press("Escape");
  const connections = (await settingsCalls(page)).filter(
    (call) => call.command === "connect_project_sources",
  );
  expect(connections.map((call) => call.args)).toEqual([
    { id: "one", paths: ["/Projects/website"], sourceId: "missing" },
    { id: "one", paths: ["/Projects/website"], sourceId: "locate" },
  ]);
});

test("local names survive shared rename and Use shared name follows the latest name", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { role: "member" });
  const name = settings.getByRole("textbox", {
    name: "Project name",
    exact: true,
  });
  await expect(name).toHaveAccessibleDescription(
    "Uses the shared name. Changes apply only on this Mac.",
  );
  await name.fill("My local project");
  await expect(name).toHaveAccessibleDescription(
    "Only on this Mac. Shared renames won’t replace this name.",
  );
  await button(settings, "Save changes").click();
  await page.evaluate(() => {
    (window as any).settingsState.projects[0].name = "Owner renamed it";
  });
  await expect(name).toHaveValue("My local project");
  await button(settings, "Use shared name").click();
  await button(settings, "Save changes").click();
  await expect(name).toHaveValue("Owner renamed it");
  expect(
    (await settingsCalls(page)).filter((call) => call.args.action === "rename"),
  ).toHaveLength(0);
});

test("sync offers exactly three single-select presets with revert and partial failure recovery", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { failBackground: true });
  await button(settings, "Sync & startup").click();
  const group = settings.getByRole("group", {
    name: "Sync interval",
    exact: true,
  });
  await expect(group.getByRole("button")).toHaveText([
    "1 min",
    "5 min",
    "15 min",
  ]);
  await button(settings, "5 min").click();
  await button(settings, "15 min").click();
  await expect(button(settings, "Save changes")).toBeDisabled();
  await button(settings, "5 min").click();
  await settings
    .getByRole("switch", { name: "Background sync", exact: true })
    .uncheck();
  await button(settings, "Save changes").click();
  await expect(settings.getByRole("alert")).toContainText(
    "Sync interval saved.",
  );
  await button(settings, "Save changes").click();
  await expect(button(settings, "Save changes")).toBeDisabled();
  expect(
    (await settingsCalls(page))
      .filter((call) => call.command === "configure")
      .map((call) => call.args.config),
  ).toEqual([
    expect.objectContaining({ syncMinutes: 5, syncMinutesChosen: true }),
  ]);
});

test("newer memory edits are preferred by default and the saved choice survives reopening Settings", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { noProjects: true });
  const save = button(settings, "Save changes");
  const newest = settings.getByRole("switch", {
    name: "Prefer newer memory edits",
    exact: true,
  });
  await button(settings, "Sync & startup").click();
  await expect(newest).toBeChecked();
  await expect(newest).toHaveAccessibleDescription(
    /this Mac uploads a memory edit.*otherwise hold.*edit made later/,
  );
  await expect(save).toBeDisabled();
  await newest.focus();
  await newest.press("Space");
  await expect(newest).not.toBeChecked();
  await button(settings, "Devices").click();
  await button(
    page.getByRole("dialog", { name: "Save your changes?" }),
    "Discard",
  ).click();
  await button(settings, "Sync & startup").click();
  await expect(newest).toBeChecked();

  await newest.uncheck();
  await save.click();
  await expect(settings.getByRole("status")).toContainText(
    "Sync preferences saved.",
  );
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await button(settings, "Sync & startup").click();
  await expect(newest).not.toBeChecked();
  await expect(save).toBeDisabled();
  expect(
    (await settingsCalls(page))
      .filter(
        ({ command, args }) =>
          command === "settings_command" &&
          args.action === "memory-newest-edit-wins",
      )
      .map(({ args }) => args.input),
  ).toEqual([{ enabled: false }]);
  expect(
    (await settingsCalls(page)).some(({ command }) => command === "configure"),
  ).toBe(false);
});

test("the saved memory conflict preference and both sync controls can change together at the compact viewport", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, { memoryNewestEditWins: false });
  await button(settings, "Sync & startup").click();
  const newest = settings.getByRole("switch", {
    name: "Prefer newer memory edits",
    exact: true,
  });
  const background = settings.getByRole("switch", {
    name: "Background sync",
    exact: true,
  });
  const interval = button(settings, "5 min");
  const save = button(settings, "Save changes");
  await expect(newest).not.toBeChecked();
  await newest.check();
  await background.uncheck();
  await interval.click();
  await save.click();
  await expect(settings.getByRole("status")).toContainText(
    "Sync preferences saved.",
  );
  await expect(newest).toBeChecked();
  await expect(background).not.toBeChecked();
  await expect(interval).toHaveAttribute("aria-pressed", "true");
  await expect(save).toBeDisabled();
  const calls = await settingsCalls(page);
  expect(calls.filter(({ command }) => command === "configure")).toHaveLength(
    1,
  );
  expect(
    calls.filter(({ command }) => command === "background_agent"),
  ).toHaveLength(1);
  expect(
    calls.filter(({ args }) => args.action === "memory-newest-edit-wins"),
  ).toHaveLength(1);
});

test("an interval moved to the new default says so until one is picked", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    interval: 5,
    intervalMigrated: true,
  });
  await button(settings, "Sync & startup").click();
  const note = settings.getByText(
    "Changed from 15 to 5 minutes, the new default.",
  );
  await expect(note).toBeVisible();
  await expect(button(settings, "5 min")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await button(settings, "15 min").click();
  await button(settings, "Save changes").click();
  await expect(settings.getByRole("status")).toContainText(
    "Sync preferences saved.",
  );
  await expect(note).toBeHidden();
});

test("choosing the interval the new default set ends its note", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    interval: 5,
    intervalMigrated: true,
  });
  await button(settings, "Sync & startup").click();
  const note = settings.getByText(
    "Changed from 15 to 5 minutes, the new default.",
  );
  await expect(note).toBeVisible();
  await expect(button(settings, "Save changes")).toBeDisabled();
  await button(settings, "5 min").click();
  await expect(note).toBeHidden();
  await button(settings, "Save changes").click();
  await expect(settings.getByRole("status")).toContainText(
    "Sync preferences saved.",
  );
  await expect(note).toBeHidden();
  expect(
    (await settingsCalls(page))
      .filter((call) => call.command === "configure")
      .map((call) => call.args.config),
  ).toEqual([
    expect.objectContaining({ syncMinutes: 5, syncMinutesChosen: true }),
  ]);
});

test("the note about the new default shows only while the interval is 5", async ({
  page,
}) => {
  // An older Orka can save 15 again and drop the marker of a picked interval.
  const settings = await settingsFixture(page, {
    interval: 15,
    intervalMigrated: true,
  });
  await button(settings, "Sync & startup").click();
  await expect(button(settings, "15 min")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await expect(settings.getByText(/the new default/)).toHaveCount(0);
});

test("changing only background sync preserves a legacy interval", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { interval: 7 });
  await button(settings, "Sync & startup").click();
  await expect(
    settings.getByText(
      "Current interval: 7 minutes. Kept until you choose a preset.",
    ),
  ).toBeVisible();
  await expect(settings.getByText(/the new default/)).toHaveCount(0);
  await settings
    .getByRole("switch", { name: "Background sync", exact: true })
    .uncheck();
  await button(settings, "Save changes").click();
  expect(
    (await settingsCalls(page)).filter((call) => call.command === "configure"),
  ).toHaveLength(0);
  expect(
    await page.evaluate(() => (window as any).settingsState.config.syncMinutes),
  ).toBe(7);
});

test("permission edit/revert, eight-field locking, and duplicate-click suppression", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { saveDelay: 800 });
  await button(settings, "Permissions").click();
  await expect(settings.getByRole("combobox")).toHaveCount(8);
  await expect(
    settings.getByRole("combobox", { name: "Admin default memory access" }),
  ).toHaveText("Contributor");
  await expect(
    settings.getByRole("combobox", { name: "Member default memory access" }),
  ).toHaveText("Reader");
  await expect(button(settings, "Save changes")).toBeDisabled();
  await choose(settings, "Member default memory access", "No access");
  await choose(settings, "Member default memory access", "Reader");
  await expect(button(settings, "Save changes")).toBeDisabled();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").evaluate(
    (element: HTMLButtonElement) => {
      element.click();
      element.click();
    },
  );
  await expect(button(settings, "Saving…")).toBeVisible();
  for (const selector of await settings.getByRole("combobox").all())
    await expect(selector).toBeDisabled();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
  await expect.poll(() => settingsSaveCount(page)).toBe(1);
  await expect(button(settings, "Save changes")).toBeDisabled();
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    ),
  ).toHaveLength(1);
});

test("memory offers three access levels and retains a saved Add only value until replaced", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await page.evaluate(() => {
    (window as any).settingsCatalog.rolePolicies.member.memory = "add";
  });
  await button(settings, "Permissions").click();
  await expect(
    settings.getByRole("combobox", { name: "Member default memory access" }),
  ).toHaveText("Add only (legacy)");
  for (const role of ["Admin", "Member"]) {
    const memory = settings.getByRole("combobox", {
      name: `${role} default memory access`,
    });
    await memory.focus();
    await page.keyboard.press("Space");
    await expect(page.getByRole("option")).toHaveText([
      "No access",
      "Reader",
      "Contributor",
    ]);
    await page.keyboard.press("Escape");
    await expect(memory).toBeFocused();
  }

  await choose(settings, "Member Sessions access", "Add only");
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
  await expect(
    settings.getByRole("combobox", { name: "Member default memory access" }),
  ).toHaveText("Add only (legacy)");
  await choose(settings, "Member default memory access", "Reader");
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();

  const saves = (await settingsCalls(page)).filter(
    (call) => call.args.action === "save-role-policy",
  );
  expect(saves.map((call) => call.args.input.policies.member.memory)).toEqual([
    "add",
    "read",
  ]);
});

test("lost policy response reconciles the original operation without another logical save", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { policyFailure: "drop" });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
  const calls = await settingsCalls(page);
  const submitted = calls.find(
    (call) => call.args.action === "save-role-policy",
  )!;
  expect(
    calls.find((call) => call.args.action === "policy-operation")?.args.input
      .operationId,
  ).toBe(submitted.args.input.operationId);
  expect(
    calls.filter((call) => call.args.action === "save-role-policy"),
  ).toHaveLength(1);
});

test("a late permission refresh cannot replace a confirmed save or its revision", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Permissions").click();
  const memories = settings.getByRole("combobox", {
    name: "Member default memory access",
    exact: true,
  });
  await expect(memories).toHaveText("Reader");
  await page.evaluate(() => {
    const w = window as any;
    const invoke = w.__TAURI_INTERNALS__.invoke;
    let held = false;
    w.__TAURI_INTERNALS__.invoke = async (command: string, args: any = {}) => {
      const result = await invoke(command, args);
      if (
        command === "governance_command" &&
        args.action === "catalog" &&
        !held
      ) {
        held = true;
        await new Promise<void>((resolve) => {
          w.releasePermissionRefresh = resolve;
        });
      }
      return result;
    };
    w.settingsState.projects[0].policyRevision++;
  });
  await page.waitForFunction(() => (window as any).releasePermissionRefresh);
  await choose(settings, "Member default memory access", "Contributor");
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
  await page.evaluate(async () => {
    (window as any).releasePermissionRefresh();
    await new Promise(requestAnimationFrame);
    await new Promise(requestAnimationFrame);
  });
  await expect(memories).toHaveText("Contributor");
  await expect(button(settings, "Save changes")).toBeDisabled();
  await choose(settings, "Member Sessions access", "Read and write");
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
  const saves = (await settingsCalls(page)).filter(
    (call) => call.args.action === "save-role-policy",
  );
  expect(saves).toHaveLength(2);
  expect(saves[1].args.input.expectedPolicyRevision).toBe(
    saves[0].args.input.expectedPolicyRevision + 1,
  );
  expect(saves[1].args.input.policies.member.memory).toBe("write");
});

test("conflict review keeps unrelated newer values and requires an explicit resave", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { policyFailure: "conflict" });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").click();
  const review = page.getByRole("dialog", {
    name: "Review latest permissions",
  });
  await expect(review).toBeVisible();
  await expect(
    review.getByRole("row", { name: /admin \/ Memories/ }),
  ).toContainText("Contributor");
  await expect(
    review.getByRole("row", { name: /member \/ Memories/ }),
  ).toContainText("Reader");
  await review.getByRole("button", { name: "Use reviewed values" }).click();
  await expect(
    settings.getByRole("combobox", {
      name: "Admin Skills access",
      exact: true,
    }),
  ).toContainText("Read only");
  await expect(
    settings.getByRole("combobox", {
      name: "Member default memory access",
      exact: true,
    }),
  ).toContainText("No access");
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
});

test("offline permission drafts do not auto-submit on reconnect", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await page.evaluate(() => {
    (window as any).settingsState.sync.online = false;
  });
  await expect(button(settings, "Save changes")).toBeDisabled({
    timeout: 10000,
  });
  await page.evaluate(() => {
    (window as any).settingsState.sync.online = true;
  });
  await expect(button(settings, "Save changes")).toBeEnabled({
    timeout: 10000,
  });
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    ),
  ).toHaveLength(0);
  await button(settings, "Save changes").click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
});

test("Save Discard and Stay navigation protect drafts, including a failed Save", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { failRename: true });
  const name = settings.getByRole("textbox", {
    name: "Project name",
    exact: true,
  });
  await name.fill("Keep this edit");
  await button(settings, "Devices").click();
  let guard = page.getByRole("dialog", { name: "Save your changes?" });
  await guard.getByRole("button", { name: "Stay", exact: true }).click();
  await expect(name).toHaveValue("Keep this edit");
  await button(settings, "Devices").click();
  guard = page.getByRole("dialog", { name: "Save your changes?" });
  await guard.getByRole("button", { name: "Save", exact: true }).click();
  await expect(guard.getByRole("alert")).toBeVisible();
  await expect(guard).toBeVisible();
  await guard.getByRole("button", { name: "Save", exact: true }).click();
  await expect(guard).toBeHidden();
  await expect(
    settings.getByRole("heading", { name: "Devices", exact: true }),
  ).toBeFocused();
  await button(settings, "General").click();
  await name.fill("Discard this");
  await button(settings, "Profile").click();
  await page
    .getByRole("dialog", { name: "Save your changes?" })
    .getByRole("button", { name: "Discard", exact: true })
    .click();
  await expect(guard).toBeHidden();
  await expect(
    settings.getByRole("heading", { name: "Profile", exact: true }),
  ).toBeFocused();
  await button(settings, "General").click();
  await expect(name).toHaveValue("Keep this edit");
});

test("loss of Owner access removes policy editing and Save without deleting local state", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await page.evaluate(() => {
    const w = window as any;
    w.settingsState.projects[0].role = "member";
    w.settingsState.projects[0].policyRevision++;
    w.settingsCatalog.owner = false;
    w.settingsCatalog.role = "member";
  });
  await expect(button(settings, "Save changes")).toHaveCount(0, {
    timeout: 10000,
  });
  await expect(settings.getByRole("combobox")).toHaveCount(0);
  // The project list already says member, but this page opened for the Owner.
  await expect(settings.locator(".settings-page-status")).toHaveText(
    "Your editing access changed. Permissions are read-only.",
  );
  expect(
    await page.evaluate(() => (window as any).settingsState.projects[0].path),
  ).toBe("/Projects/orka");
});

test("a member made the Owner while Permissions is open can edit once a failed reload is retried", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { role: "member" });
  await button(settings, "Permissions").click();
  await expect(
    settings.getByText("Default memory access").first(),
  ).toBeVisible();
  await expect(settings.getByRole("combobox")).toHaveCount(0);
  await page.evaluate(() => {
    const w = window as any;
    w.settingsControls.failRefresh = true;
    w.settingsState.projects[0].role = "owner";
    w.settingsState.projects[0].policyRevision++;
    w.settingsCatalog.owner = true;
    w.settingsCatalog.role = "owner";
  });
  // The page still shows the catalog it loaded for the member.
  const failed = settings
    .getByRole("alert")
    .filter({ hasText: "Couldn’t refresh permissions." });
  await expect(failed).toBeVisible({ timeout: 10000 });
  await page.evaluate(() => {
    (window as any).settingsControls.failRefresh = false;
  });
  await failed.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(failed).toHaveCount(0);
  await choose(settings, "Member default memory access", "No access");
  await expect(button(settings, "Save changes")).toBeVisible();
  await expect(settings.locator(".settings-page-status")).toBeEmpty();
});

for (const state of ["empty", "unavailable"] as const)
  test(`devices distinguish ${state} and never infer a connection badge`, async ({
    page,
  }, info) => {
    const settings = await settingsFixture(page, { devices: state });
    await button(settings, "Devices").click();
    await expect(
      settings.getByText(
        state === "empty" ? "No Macs to show." : "Couldn’t load your Macs.",
        { exact: false },
      ),
    ).toBeVisible();
    await expect(settings.getByText(/^(Connected|Disconnected)$/)).toHaveCount(
      0,
    );
    await page.screenshot({ path: info.outputPath(`devices-${state}.png`) });
  });

test("members create a join link, promote explicitly, and confirm removal", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Members").click();
  const members = settings.getByRole("list");
  await expect(
    members.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  await expect(members.getByText("You", { exact: true })).toBeVisible();
  await button(settings, "Invite member").click();
  const invite = page.getByRole("dialog", {
    name: "Invite member",
    exact: true,
  });
  await invite
    .getByRole("button", { name: "Copy invite link", exact: true })
    .click();
  await expect(
    invite.getByRole("textbox", { name: "Invite link" }),
  ).toHaveValue("https://test.orka/join/join-once");
  await invite.getByRole("button", { name: "Done", exact: true }).click();
  await choose(settings, "Role for Jamie Rivera", "Admin");
  await expect(settings.getByText("Role updated.")).toBeVisible();
  await button(settings, "Actions for Jamie Rivera").click();
  await page
    .getByRole("menuitem", { name: "Remove Admin", exact: true })
    .click();
  const confirm = page.getByRole("dialog", {
    name: "Remove member?",
    exact: true,
  });
  await confirm.getByRole("button", { name: "Stay", exact: true }).click();
  await expect(
    members.getByText("Jamie Rivera", { exact: true }),
  ).toBeVisible();
});

for (const [width, height] of [
  [1440, 900],
  [1160, 800],
  [900, 640],
])
  test(`six settings layouts, keyboard access, long content, and Skullet geometry at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height });
    const settings = await settingsFixture(page, { long: true, delay: 500 });
    for (const section of [
      "General",
      "Profile",
      "Devices",
      "Sync & startup",
      "Members",
      "Permissions",
    ]) {
      await button(settings, section).click();
      await expect(
        settings.getByRole("heading", { name: section, exact: true }),
      ).toBeVisible();
      if (section === "Permissions")
        await expect(button(settings, "Save changes")).toBeDisabled();
      const initialPermissionGeometry =
        section === "Permissions"
          ? {
              title: await settings
                .getByRole("heading", { name: "Permissions", exact: true })
                .boundingBox(),
              owner: await settings
                .getByRole("region", { name: "Owner permissions", exact: true })
                .boundingBox(),
            }
          : null;
      if (section === "Members" || section === "Permissions") {
        await page.waitForTimeout(220);
        await page.screenshot({
          path: info.outputPath(
            `${section.toLowerCase()}-loading-${width}.png`,
          ),
        });
      }
      if (section === "Permissions")
        await expect(settings.getByRole("combobox")).toHaveCount(8);
      else if (section === "Members")
        await expect(
          settings
            .getByRole("list")
            .getByText("jamie@example.com", { exact: true }),
        ).toBeVisible();
      else if (section === "Devices")
        await expect(
          settings.getByRole("list").getByText("This Mac", { exact: true }),
        ).toBeVisible();
      await expect(settings.locator('[aria-hidden="true"][inert]')).toHaveCount(
        0,
      );
      if (initialPermissionGeometry) {
        const loadedTitle = await settings
          .getByRole("heading", { name: "Permissions", exact: true })
          .boundingBox();
        const loadedOwner = await settings
          .getByRole("region", { name: "Owner permissions", exact: true })
          .boundingBox();
        await writeFile(
          info.outputPath(`permissions-header-${width}.json`),
          JSON.stringify(
            {
              width,
              initial: initialPermissionGeometry,
              loaded: { title: loadedTitle, owner: loadedOwner },
            },
            null,
            2,
          ),
        );
        expect(loadedTitle!.y).toBeCloseTo(
          initialPermissionGeometry.title!.y,
          1,
        );
        expect(loadedOwner!.y).toBeCloseTo(
          initialPermissionGeometry.owner!.y,
          1,
        );
      }
      await page.screenshot({
        path: info.outputPath(
          `${section.toLowerCase().replaceAll(" ", "-")}-${width}.png`,
        ),
      });
      if (section === "Permissions") {
        const select = settings.getByRole("combobox").last();
        await select.focus();
        await page.keyboard.press("Space");
        const menu = page.getByRole("listbox");
        await expect(menu).toBeVisible();
        const popup = await menu.boundingBox();
        expect(popup!.x).toBeGreaterThanOrEqual(0);
        expect(popup!.y).toBeGreaterThanOrEqual(0);
        expect(popup!.x + popup!.width).toBeLessThanOrEqual(width);
        expect(popup!.y + popup!.height).toBeLessThanOrEqual(height);
        await page.screenshot({
          path: info.outputPath(`permission-menu-${width}.png`),
        });
        await page.keyboard.press("Escape");
        await expect(select).toBeFocused();
      }
      const bounds = await settings.boundingBox();
      expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(width);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBeLessThanOrEqual(width);
    }
    expect(
      (await new AxeBuilder({ page }).include(".settings-workspace").analyze())
        .violations,
    ).toEqual([]);
    const diagnostic = await settingsFixture(page, {
      long: true,
      delay: 500,
      debug: true,
    });
    for (const section of ["Members", "Permissions"]) {
      await button(diagnostic, section).click();
      await expect(
        diagnostic.getByRole("heading", { name: section, exact: true }),
      ).toBeVisible();
      await page.waitForTimeout(220);
      await page.screenshot({
        path: info.outputPath(
          `debug-${section.toLowerCase()}-loading-${width}.png`,
        ),
      });
      await expect(
        diagnostic.locator('[aria-hidden="true"][inert]'),
      ).toHaveCount(0);
      await page.screenshot({
        path: info.outputPath(`debug-${section.toLowerCase()}-${width}.png`),
      });
    }
  });

test("service validation, cancellation, and failed switching keep the current account", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Profile").click();
  await button(settings, "Move to self-hosted").click();
  await button(settings, "Self-hosted").click();
  const url = settings.getByRole("textbox", {
    name: "Self-hosted service URL",
    exact: true,
  });
  await url.fill("not a service");
  await expect(settings.getByRole("alert")).toContainText(
    "Enter a valid server address",
  );
  await expect(button(settings, "Review change")).toBeDisabled();
  await url.fill("https://other.orka");
  await button(settings, "Review change").click();
  await expect(
    settings.getByText("Existing projects and queued changes", {
      exact: false,
    }),
  ).toBeVisible();
  await expect(
    settings.getByText(
      "Thencee updates your assistants for this service and signs out the ones that connect through Hosted MCP. Restart any that are open. Settings → Connections lists any you need to sign out yourself.",
    ),
  ).toBeVisible();
  await button(settings, "Cancel").click();
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.command === "switch_service",
    ),
  ).toHaveLength(0);
  await button(settings, "Move to self-hosted").click();
  await button(settings, "Self-hosted").click();
  await expect(url).toHaveValue("https://selfhost.orka");
  await button(settings, "Review change").click();
  await page.evaluate(() => {
    (window as any).settingsControls.failSwitch = true;
  });
  await button(settings, "Switch service and sign in").click();
  await expect(settings.getByRole("alert")).toContainText(
    "Service changed during validation",
  );
  expect(await page.evaluate(() => (window as any).settingsState.user)).toBe(
    "owner",
  );
  expect(
    await page.evaluate(() => (window as any).settingsState.config.apiUrl),
  ).toBe("https://test.orka");
});

test("profile drafts guard service setup and confirmed sign-out clears the Settings scope", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Profile").click();
  await settings
    .getByRole("textbox", { name: "Display name", exact: true })
    .fill("Unsaved name");
  await button(settings, "Move to self-hosted").click();
  const guard = page.getByRole("dialog", {
    name: "Save your changes?",
    exact: true,
  });
  await guard.getByRole("button", { name: "Stay", exact: true }).click();
  await expect(
    settings.getByRole("textbox", { name: "Display name", exact: true }),
  ).toHaveValue("Unsaved name");
  await button(settings, "Sign out").click();
  await guard.getByRole("button", { name: "Discard", exact: true }).click();
  const confirm = page.getByRole("dialog", { name: "Sign out?", exact: true });
  await expect(confirm).toContainText(
    "Assistants that connect through Hosted MCP are signed out too, so restart any that are open. Settings → Connections lists any you need to sign out yourself.",
  );
  await confirm.getByRole("button", { name: "Stay", exact: true }).click();
  await button(settings, "Sign out").click();
  await confirm.getByRole("button", { name: "Sign out", exact: true }).click();
  await expect(settings).toHaveCount(0);
  // Signing out here signs the assistants out too.
  expect(
    (await settingsCalls(page)).filter((call) => call.command === "sign_out"),
  ).toEqual([{ command: "sign_out", args: {} }]);
  await expect(
    page.getByRole("heading", {
      name: "Sign in to Thencee",
    }),
  ).toBeVisible();
});

test("delayed policy responses cannot grant Owner controls in a different project", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { delay: 700 });
  await button(settings, "Permissions").click();
  await page
    .getByRole("combobox", { name: "Select project", exact: true })
    .click();
  await page.getByRole("option", { name: "Website", exact: true }).click();
  await expect(button(settings, "Save changes")).toHaveCount(0);
  await expect(
    settings.getByRole("heading", { name: "Permissions", exact: true }),
  ).toBeVisible();
  await expect(
    settings.getByRole("region", { name: "Member permissions" }),
  ).toContainText("No access");
  await expect(button(settings, "Save changes")).toHaveCount(0);
  await expect(settings.getByRole("combobox")).toHaveCount(0);
  await page.waitForTimeout(800);
  await expect(button(settings, "Save changes")).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    ),
  ).toHaveLength(0);
});

test("migration explains existing and new-item access and requires explicit acknowledgement", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { legacy: true });
  await button(settings, "Permissions").click();
  await expect(button(settings, "Save changes")).toHaveCount(0);
  await button(settings, "Review access changes").click();
  const dialog = page.getByRole("dialog", {
    name: "Review role migration",
    exact: true,
  });
  const instructions = dialog.getByRole("row").filter({
    has: page.getByText("Project instructions", { exact: true }),
  });
  await expect(instructions.getByRole("cell").nth(1)).toContainText(
    "Existing items: Suggest changes for approval",
  );
  await expect(instructions.getByRole("cell").nth(1)).toContainText(
    "New items: Suggest for approval",
  );
  await expect(instructions.getByRole("cell").nth(2)).toContainText(
    "Existing items: Read only",
  );
  await expect(instructions.locator("[data-changed]")).toHaveCount(2);
  const sessions = dialog.getByRole("row").filter({
    has: page.getByText("Sessions", { exact: true }),
  });
  await expect(sessions.getByRole("cell").nth(1)).toContainText(
    "Existing items: Read and write",
  );
  await expect(sessions.getByRole("cell").nth(1)).toContainText(
    "New items: Publish directly",
  );
  await expect(dialog).not.toContainText("legacy / legacy");
  await expect(dialog).toContainText(
    "Restricted files and sources can further limit",
  );
  const migrate = dialog.getByRole("button", {
    name: "Confirm migration",
    exact: true,
  });
  await expect(migrate).toBeDisabled();
  await dialog.getByRole("checkbox").check();
  await migrate.click();
  await expect(settings.getByText("Permissions saved.")).toBeVisible();
  const saved = (await settingsCalls(page)).filter(
    (call) => call.args.action === "save-role-policy",
  );
  expect(saved).toHaveLength(1);
  expect(saved[0].args.input.migrationHash).toBe("a".repeat(64));
});

test("migration uses each current role and personal exceptions in the comparison", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { legacy: true });
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (command: string, args: any) => {
      const result = await invoke(command, args);
      if (
        command === "governance_command" &&
        args.action === "migration-preview"
      ) {
        result.previous.members.push({ user_id: "admin", role: "admin" });
        result.previous.memberRules.push({
          user_id: "member",
          class: "plan",
          rule: { mode: "hidden", create: "suggest", canShare: false },
        });
      }
      return result;
    };
  });
  await button(settings, "Permissions").click();
  await button(settings, "Review access changes").click();
  const dialog = page.getByRole("dialog", { name: "Review role migration" });
  const admin = dialog
    .getByRole("row")
    .filter({ hasText: "Alex Chen" })
    .filter({
      has: page.getByText("Project instructions", { exact: true }),
    });
  await expect(admin.getByRole("cell").nth(2)).toContainText(
    "Existing items: Read and write",
  );
  await expect(admin.getByRole("cell").nth(2)).toContainText(
    "New items: Publish directly",
  );
  const member = dialog
    .getByRole("row")
    .filter({ hasText: "Jamie Rivera" })
    .filter({
      has: page.getByText("Plans", { exact: true }),
    });
  await expect(member.getByRole("cell").nth(1)).toContainText(
    "Existing items: No access",
  );
  await expect(member.getByRole("cell").nth(1)).toContainText(
    "New items: Suggest for approval",
  );
  await expect(member.getByRole("cell").nth(2)).toContainText(
    "New items: Publish directly",
  );
  await expect(dialog).toContainText("People keep their current roles");
  await dialog.getByRole("button", { name: "Stay", exact: true }).click();
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    ),
  ).toHaveLength(0);
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
])
  for (const legacy of [false, true])
    test(`permission comparison keeps actions visible at ${viewport.width}×${viewport.height} (${legacy ? "migration" : "conflict"})`, async ({
      page,
    }) => {
      await page.setViewportSize(viewport);
      const settings = await settingsFixture(
        page,
        legacy ? { legacy: true } : { policyFailure: "conflict" },
      );
      await button(settings, "Permissions").click();
      if (legacy) await button(settings, "Review access changes").click();
      else {
        await choose(settings, "Member default memory access", "No access");
        await button(settings, "Save changes").click();
      }
      const review = page.getByRole("dialog", {
        name: legacy ? "Review role migration" : "Review latest permissions",
      });
      await expect(review).toBeVisible();
      await settled(review);
      const body = review.getByRole("region", {
        name: legacy ? "Migration comparison" : "Permission comparison",
      });
      const action = review.getByRole("button", {
        name: legacy ? "Confirm migration" : "Use reviewed values",
        exact: true,
      });
      const bounds = await review.boundingBox();
      expect(bounds!.width).toBeCloseTo(640, 0);
      expect(bounds!.height).toBeLessThanOrEqual(viewport.height - 48 + 1);
      await expect(action).toBeInViewport({ ratio: 1 });
      const before = await action.boundingBox();
      await body.evaluate((element) => {
        element.scrollTop = element.scrollHeight;
      });
      const after = await action.boundingBox();
      expect(after!.y).toBeCloseTo(before!.y, 0);
      await expect(action).toBeInViewport({ ratio: 1 });
      const scroll = await body.evaluate((element) => ({
        top: element.scrollTop,
        width: element.clientWidth,
        scrollWidth: element.scrollWidth,
        overflows: element.scrollHeight > element.clientHeight,
      }));
      expect(scroll.scrollWidth).toBeLessThanOrEqual(scroll.width + 1);
      if (legacy || viewport.height === 640)
        expect(scroll.overflows ? scroll.top : 1).toBeGreaterThan(0);
      expect(
        await review.evaluate(
          (element) => element.scrollHeight - element.clientHeight,
        ),
      ).toBeLessThanOrEqual(1);
    });

test("retained restrictions resolve content and source names with readable access and safe fallbacks", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await page.evaluate(() => {
    const current = window as any;
    current.settingsCatalog.resourceRules = [
      { resourceId: "known-memory", userId: "member", rule: { mode: "read" } },
      { resourceId: "source-one", userId: "admin", rule: { mode: "hidden" } },
      {
        resourceId: "historical-env-set",
        userId: "member",
        rule: { mode: "hidden" },
      },
      {
        resourceId: "unavailable-resource",
        userId: "missing-member",
        rule: { mode: "suggest" },
      },
    ];
    current.settingsCatalog.envSets = [
      {
        resourceId: "historical-env-set",
        title: "Historical test publication",
      },
    ];
    const resource = {
      resourceId: "known-memory",
      sourceId: "source-one",
      kind: "memory",
      source: "shared",
      logicalPath: "memory/deployment.md",
      title: "Deployment notes",
      projectId: "one",
      revision: 1,
      files: [],
      owner: "owner",
      updatedBy: "owner",
      updatedAt: "2026-11-13T00:00:00Z",
      hash: "a".repeat(64),
      deleted: false,
    };
    current.settingsState.resources = [
      { ...resource, projectId: "two", title: "Other project content" },
      resource,
    ];
  });
  await button(settings, "Permissions").click();
  const summary = settings.getByText(
    "Retained file and source restrictions (3)",
    { exact: true },
  );
  await expect(summary).toBeVisible();
  await summary.click();
  const list = settings.locator(".settings-restrictions");
  const memory = list
    .getByRole("listitem")
    .filter({ hasText: "Deployment notes" });
  await expect(memory).toBeVisible({ timeout: 10000 });
  await expect(memory).toContainText("orka · memory/deployment.md");
  await expect(memory).toContainText("Jamie Rivera");
  await expect(memory).toContainText("Read only");
  const source = list
    .getByRole("listitem")
    .filter({ hasText: "Source folder" });
  await expect(source.getByText("orka", { exact: true })).toBeVisible();
  await expect(source).toContainText("Alex Chen");
  await expect(source).toContainText("No access");
  const unavailable = list
    .getByRole("listitem")
    .filter({ hasText: "Content unavailable" });
  await expect(unavailable).toContainText("Name unavailable on this Mac");
  await expect(unavailable).toContainText("ID: unavailable-resource");
  await expect(unavailable).toContainText("Suggest changes for approval");
  await expect(list).not.toContainText("Other project content");
  await expect(list).not.toContainText("Historical test publication");
  await expect(list).not.toContainText("historical-env-set");
});

for (const navigateAway of [false, true])
  test(`failed migration retries the original submission${navigateAway ? " after navigation" : " in place"}`, async ({
    page,
  }) => {
    const settings = await settingsFixture(page, {
      legacy: true,
      policyFailure: "offline",
    });
    await button(settings, "Permissions").click();
    await button(settings, "Review access changes").click();
    const migration = page.getByRole("dialog", {
      name: "Review role migration",
    });
    await migration.getByRole("checkbox").check();
    await migration.getByRole("button", { name: "Confirm migration" }).click();
    await expect(button(settings, "Retry save")).toBeEnabled();
    await expect(button(settings, "Review access changes")).toBeDisabled();

    if (navigateAway) {
      await button(settings, "Devices").click();
      await page
        .getByRole("dialog", { name: "Save your changes?", exact: true })
        .getByRole("button", { name: "Leave and check later", exact: true })
        .click();
      await button(settings, "Permissions").click();
      await expect(button(settings, "Review access changes")).toBeDisabled();
      await button(settings, "Check save").click();
      await expect(button(settings, "Retry save")).toBeEnabled();
    }
    await page.evaluate(() => {
      (window as any).settingsControls.policyFailure = "";
    });
    expect(
      (await settingsCalls(page)).filter(
        (call) => call.args.action === "save-role-policy",
      ),
    ).toHaveLength(1);
    await button(settings, "Retry save").click();
    await expect(settings.getByText("Permissions saved.")).toBeVisible();
    await expect(button(settings, "Review access changes")).toHaveCount(0);
    await expect(button(settings, "Save changes")).toBeDisabled();
    await expect(
      settings.getByRole("combobox", {
        name: "Member default memory access",
        exact: true,
      }),
    ).toBeEnabled();
    const saves = (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    );
    expect(saves).toHaveLength(2);
    expect(saves[0].args.input.migrationHash).toBe("a".repeat(64));
    expect(saves[1].args.input).toEqual(saves[0].args.input);
  });

test("slow loading stays inert, announces once, permits navigation, and ignores late results", async ({
  page,
}, info) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  // The app asks for the member list when the project loads, and Members
  // waits on that request. Hold its answer rather than delaying it: a delay
  // starts before Members opens, so its answer can come before the notice.
  const settings = await settingsFixture(page, { deferCatalog: true });
  await button(settings, "Members").click();
  await expect(settings.getByRole("status")).toHaveText("Loading members…");
  await expect(button(settings, "Invite member")).toHaveCount(0);
  await expect(settings.getByRole("listitem")).toHaveCount(0);
  await expect(settings.locator('[aria-hidden="true"][inert]')).not.toHaveCount(
    0,
  );
  await page.screenshot({
    path: info.outputPath("members-reduced-motion-loading.png"),
  });
  await expect(
    settings.getByText(
      "Still loading members. You can use the other settings.",
    ),
  ).toBeVisible({ timeout: 10000 });
  await button(settings, "General").click();
  await expect(
    settings.getByRole("textbox", { name: "Project name", exact: true }),
  ).toBeEditable();
  await page.evaluate(() => (window as any).settingsControls.finishCatalog());
  // The query notifies the app in a timer after the answer. Two timers later,
  // the app has rendered whatever the late answer changes.
  await page.evaluate(
    () => new Promise((resolve) => setTimeout(() => setTimeout(resolve))),
  );
  await expect(
    settings.getByRole("heading", { name: "General", exact: true }),
  ).toBeVisible();
  await expect(settings.getByRole("listitem")).toHaveCount(0);
});

test("a revisited settings section shows the last content while it refreshes", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    noCachedDevices: true,
    deviceRows: [
      {
        id: "mac",
        name: "Fixture laptop",
        seen_at: "2026-11-07T09:30:00Z",
        hardwareFamily: "laptop",
      },
    ],
  });
  const memories = settings.getByRole("combobox", {
    name: "Member default memory access",
    exact: true,
  });
  const devices = settings.getByRole("listitem");
  await button(settings, "Permissions").click();
  await expect(memories).toHaveText("Reader");
  await button(settings, "Devices").click();
  await expect(devices).toHaveText(/Fixture laptop/);
  await button(settings, "General").click();
  await page.evaluate(() => {
    (window as any).settingsControls.delay = 60_000;
  });
  const reads = async (action: string) =>
    (await settingsCalls(page)).filter((call) => call.args.action === action)
      .length;
  const loading = settings.getByRole("status").filter({ hasText: /^Loading/ });
  const catalogReads = await reads("catalog");
  await button(settings, "Permissions").click();
  await expect.poll(() => reads("catalog")).toBeGreaterThan(catalogReads);
  await expect(memories).toHaveText("Reader");
  await expect(memories).toBeEnabled();
  await expect(settings.locator('[aria-busy="true"]')).toHaveCount(0);
  await expect(loading).toHaveCount(0);
  const deviceReads = await reads("devices");
  await button(settings, "Devices").click();
  await expect.poll(() => reads("devices")).toBeGreaterThan(deviceReads);
  await expect(devices).toHaveText(/Fixture laptop/);
  await expect(settings.locator('[aria-busy="true"]')).toHaveCount(0);
  await expect(loading).toHaveCount(0);
});

test("initial errors end loading and Retry restores real rows", async ({
  page,
}, info) => {
  const settings = await settingsFixture(page, { failInitial: true });
  await button(settings, "Members").click();
  await expect(settings.getByRole("alert")).toContainText(
    "Members are unavailable",
  );
  await expect(settings.locator('[aria-busy="true"]')).toHaveCount(0);
  await expect(settings.getByRole("status")).toHaveCount(0);
  await page.screenshot({ path: info.outputPath("members-error-retry.png") });
  await page.evaluate(() => {
    (window as any).settingsControls.failRefresh = false;
  });
  await button(settings, "Retry").click();
  await expect(settings.getByRole("listitem")).toHaveCount(3);
  await expect(settings.getByRole("alert")).toHaveCount(0);
});

test("refresh failure retains confirmed members, focus, and editable role controls", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await button(settings, "Members").click();
  await expect(settings.getByRole("listitem")).toHaveCount(3);
  const role = settings.getByRole("combobox", {
    name: "Role for Jamie Rivera",
    exact: true,
  });
  await role.focus();
  await page.evaluate(() => {
    const w = window as any;
    w.settingsControls.failRefresh = true;
    w.settingsState.projects[0].policyRevision++;
  });
  await expect(settings.getByRole("alert")).toContainText(
    "Couldn’t refresh members",
    { timeout: 10000 },
  );
  await expect(settings.getByRole("listitem")).toHaveCount(3);
  await expect(role).toBeFocused();
  await expect(settings.locator('[aria-busy="true"]')).toHaveCount(0);
  await page.evaluate(() => {
    const w = window as any;
    w.settingsControls.failRefresh = false;
    w.settingsCatalog.members[1].name = "Alex Updated";
  });
  await button(settings, "Retry").click();
  await expect(settings.getByRole("list")).toContainText("Alex Updated");
});

test("unknown background preference stays unavailable until the local snapshot confirms it", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { missingPreferences: true });
  await button(settings, "Sync & startup").click();
  await expect(
    settings.getByRole("switch", { name: "Background sync", exact: true }),
  ).toHaveCount(0);
  await expect(button(settings, "15 min")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await expect(button(settings, "Save changes")).toBeDisabled();
  await settings
    .getByRole("switch", { name: "Prefer newer memory edits", exact: true })
    .uncheck();
  await button(settings, "Save changes").click();
  await expect(
    settings.getByRole("status").filter({ hasText: "Sync preferences saved." }),
  ).toBeVisible();
  const calls = await settingsCalls(page);
  expect(
    calls.filter(
      ({ command }) =>
        command === "configure" || command === "background_agent",
    ),
  ).toHaveLength(0);
  expect(
    calls.filter(({ args }) => args.action === "memory-newest-edit-wins"),
  ).toHaveLength(1);
  await page.evaluate(() => {
    (window as any).settingsState.background = false;
  });
  await expect(
    settings.getByRole("switch", { name: "Background sync", exact: true }),
  ).not.toBeChecked({ timeout: 10000 });
  await expect(button(settings, "Save changes")).toBeDisabled();
});

test("an uncertain save stays locked across navigation and editing access loss", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    policyFailure: "offline",
    saveDelay: 300,
  });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").click();
  await expect(button(settings, "Retry save")).toBeEnabled();
  for (const field of await settings.getByRole("combobox").all())
    await expect(field).toBeDisabled();
  await button(settings, "Devices").click();
  await page
    .getByRole("dialog", { name: "Save your changes?", exact: true })
    .getByRole("button", { name: "Leave and check later", exact: true })
    .click();
  await button(settings, "Permissions").click();
  await expect(button(settings, "Check save")).toBeEnabled();
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    ),
  ).toHaveLength(1);
  await page.evaluate(() => {
    const w = window as any;
    w.settingsControls.policyFailure = "";
    w.settingsState.projects[0].role = "member";
    w.settingsState.projects[0].policyRevision++;
    w.settingsCatalog.owner = false;
    w.settingsCatalog.role = "member";
  });
  await expect(button(settings, "Save changes")).toHaveCount(0, {
    timeout: 10000,
  });
  await expect(button(settings, "Check save")).toHaveCount(0);
  await expect(settings.getByRole("combobox")).toHaveCount(0);
});

test("a successful response arriving after ownership loss cannot restore editing authority", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { saveDelay: 4500 });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").click();
  await expect(button(settings, "Saving…")).toBeDisabled();
  await page.evaluate(() => {
    const w = window as any;
    w.settingsState.projects[0].role = "member";
    w.settingsState.projects[0].policyRevision++;
    w.settingsCatalog.owner = false;
    w.settingsCatalog.role = "member";
  });
  await expect(settings.getByRole("combobox")).toHaveCount(0, {
    timeout: 10000,
  });
  await page.waitForTimeout(4700);
  await expect(button(settings, "Save changes")).toHaveCount(0);
  await expect(settings.getByText("Permissions saved.")).toHaveCount(0);
  expect(
    await page.evaluate(() => (window as any).settingsState.projects[0].path),
  ).toBe("/Projects/orka");
});

test("cached member identities stay readable while refresh fails and older services keep their rules", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    cachedMembers: true,
    failInitial: true,
    olderService: true,
  });
  await button(settings, "Members").click();
  await expect(settings.getByRole("list")).toContainText("Jamie Rivera");
  await expect(settings.getByRole("alert")).toContainText(
    "Couldn’t refresh members",
  );
  await expect(settings.locator('[aria-busy="true"]')).toHaveCount(0);
  await page.evaluate(() => {
    (window as any).settingsControls.failRefresh = false;
  });
  await button(settings, "Permissions").click();
  await expect(
    settings.getByText("This service needs an update", { exact: false }),
  ).toBeVisible();
  await expect(button(settings, "Save changes")).toHaveCount(0);
  await expect(settings.getByRole("combobox")).toHaveCount(0);
});

test("a fast profile load reveals usable fields without holding them behind a skeleton", async ({
  page,
}, info) => {
  const settings = await settingsFixture(page, { noProfile: true, delay: 30 });
  await button(settings, "Profile").click();
  const name = settings.getByRole("textbox", {
    name: "Display name",
    exact: true,
  });
  await expect(name).toHaveValue("Morgan Taylor");
  await name.fill("Ready immediately");
  await expect(button(settings, "Save profile")).toBeEnabled();
  await page.screenshot({ path: info.outputPath("profile-fast-reveal.png") });
});

test("sign-out clears an uncertain policy operation before the same account returns", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { policyFailure: "offline" });
  await button(settings, "Permissions").click();
  await choose(settings, "Member default memory access", "No access");
  await button(settings, "Save changes").click();
  await expect(button(settings, "Retry save")).toBeEnabled();
  await button(settings, "Profile").click();
  await page
    .getByRole("dialog", { name: "Save your changes?", exact: true })
    .getByRole("button", { name: "Leave and check later", exact: true })
    .click();
  await button(settings, "Sign out").click();
  await page
    .getByRole("dialog", { name: "Sign out?", exact: true })
    .getByRole("button", { name: "Sign out", exact: true })
    .click();
  await expect(settings).toHaveCount(0);
  await page.evaluate(() => {
    (window as any).settingsState.user = "owner";
  });
  await page
    .getByRole("button", { name: "Settings", exact: true })
    .click({ timeout: 10000 });
  await button(settings, "Permissions").click();
  await expect(
    settings.getByRole("combobox", {
      name: "Member default memory access",
      exact: true,
    }),
  ).toContainText("Reader");
  await expect(button(settings, "Save changes")).toBeDisabled();
  await expect(button(settings, "Check save")).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      (call) => call.args.action === "save-role-policy",
    ),
  ).toHaveLength(1);
});

for (const width of [1160, 900])
  test(`email invite is primary in member settings at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    const settings = await settingsFixture(page, { emailInvites: true });
    await button(settings, "Members").click();
    await button(settings, "Invite member").click();
    const dialog = page.getByRole("dialog", {
      name: "Invite member",
      exact: true,
    });
    await expect(dialog.getByLabel("Email address")).toBeFocused();
    await expect(button(dialog, "Send invite")).toBeDisabled();
    await dialog.getByLabel("Email address").fill("Person@Example.com");
    expect(
      (await new AxeBuilder({ page }).include('[role="dialog"]').analyze())
        .violations,
    ).toEqual([]);
    await button(dialog, "Send invite").click();
    await expect(dialog.getByRole("status")).toContainText(
      "Invite sent to person@example.com",
    );
    const invitations = (await settingsCalls(page)).filter(
      (c) => c.command === "cloud_action" && c.args.action === "invite",
    );
    expect(invitations).toHaveLength(1);
    expect(invitations[0].args.input.email).toBe("person@example.com");
    await button(dialog, "Done").click();
    const pending = settings.getByRole("region", {
      name: "Pending invites",
      exact: true,
    });
    await expect(pending.getByText("person@example.com")).toBeVisible();
    await expect(pending.getByText("Pending", { exact: true })).toBeVisible();
  });

for (const role of ["owner", "admin"] as const)
  test(`${role} sees pending invites separately from current members`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width: 900, height: 640 });
    const email = "teammate-with-a-long-email-address@example.com";
    const settings = await settingsFixture(page, {
      role,
      pendingInvites: [{ email, expiresAt: "2026-11-14T12:00:00Z" }],
    });
    await button(settings, "Members").click();
    const pending = settings.getByRole("region", {
      name: "Pending invites",
      exact: true,
    });
    await expect(pending.getByText(email, { exact: true })).toBeVisible();
    await expect(pending.getByText("Pending", { exact: true })).toBeVisible();
    await expect(pending.getByText("Member", { exact: true })).toBeVisible();
    await expect(pending.locator("time")).toHaveAttribute(
      "datetime",
      "2026-11-14T12:00:00Z",
    );
    await expect(pending.getByRole("combobox")).toHaveCount(0);
    await expect(pending.getByRole("button")).toHaveAccessibleName(
      "Actions for invite to " + email,
    );
    expect(
      (await new AxeBuilder({ page }).include(".settings-panel").analyze())
        .violations,
    ).toEqual([]);
    await page.screenshot({ path: info.outputPath(`pending-${role}.png`) });
    await button(settings, "Profile").click();
    await page.evaluate(() => {
      (window as any).settingsCatalog.pendingInvites = [];
    });
    await button(settings, "Members").click();
    await expect(pending).toHaveCount(0);
    await expect(
      settings.getByRole("list").getByText("Jamie Rivera", { exact: true }),
    ).toBeVisible();
  });

test("ordinary members do not render invite recipients", async ({ page }) => {
  const settings = await settingsFixture(page, {
    role: "member",
    pendingInvites: [
      { email: "private@example.com", expiresAt: "2026-11-14T12:00:00Z" },
    ],
  });
  await button(settings, "Members").click();
  await expect(
    settings.getByRole("list").getByText("Jamie Rivera", { exact: true }),
  ).toBeVisible();
  await expect(settings.getByText("private@example.com")).toHaveCount(0);
  await expect(button(settings, "Invite member")).toHaveCount(0);
});
test("failed email invite preserves the address and offers an invite link", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    emailInvites: true,
    failEmailInvite: true,
  });
  await button(settings, "Members").click();
  await button(settings, "Invite member").click();
  const dialog = page.getByRole("dialog", {
    name: "Invite member",
    exact: true,
  });
  await dialog.getByLabel("Email address").fill("teammate@example.com");
  await button(dialog, "Send invite").click();
  await expect(dialog.getByRole("alert")).toContainText("could not be sent");
  await expect(dialog.getByLabel("Email address")).toHaveValue(
    "teammate@example.com",
  );
  await dialog
    .getByRole("group", { name: "Invite method", exact: true })
    .getByRole("button", { name: "Link", exact: true })
    .click();
  await button(dialog, "Copy invite link").click();
  await expect(dialog.getByLabel("Invite link")).toHaveValue(
    "https://test.orka/join/join-once",
  );
});
