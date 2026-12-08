import {
  test,
  expect,
  type Page,
  type TestInfo,
  type Locator,
} from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";

import {
  repositoryConnectionsFixture as fixture,
  type ConnectionCheck,
} from "./fixtures/repository-connections.js";

async function capture(page: Page, info: TestInfo, name: string) {
  await page.screenshot({
    path: info.outputPath(`${name}.png`),
    animations: "disabled",
  });
}
const panel = (page: Page) =>
  page.getByRole("region", { name: "Project repositories" });
const picker = (page: Page) =>
  page.getByRole("dialog", { name: "Connect repository", exact: true });
const calls = (page: Page) => page.evaluate(() => window.repositoryCalls);
async function choose(page: Page, control: Locator, value: string) {
  await control.click();
  const labels: Record<string, string> = {
    "8484": "fixtures/web-app · Private",
    "9999": "fixtures/another-app · Private",
    "17": "fixtures",
    "18": "team",
  };
  await page.getByRole("option", { name: labels[value], exact: true }).click();
}

test("the GitHub picker opens recovery for a conflicting connected checkout", async ({
  page,
}) => {
  await fixture(page, { repositoryConflict: true });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await picker(page)
    .getByRole("combobox", { name: "Repository", exact: true })
    .click();
  await page
    .getByRole("option", {
      name: "fixtures/private-repo · Private",
      exact: true,
    })
    .click();
  await picker(page)
    .getByRole("button", { name: "Repair connection", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Connect repository folder",
  });
  await expect(dialog).toContainText("/Projects/private-repo");
  expect(
    (await calls(page)).filter(
      ({ action }) => action === "clone" || action === "add-source",
    ),
  ).toHaveLength(0);
});

test("General keeps local folder actions available and waits for confirmed GitHub status", async ({
  page,
}) => {
  await fixture(page, { deferConnectionChecks: true });
  const section = page.getByRole("region", { name: "Source folders" });
  const finish = (stage: ConnectionCheck) =>
    page.evaluate(
      (stage) => window.repositoryControl.finishCheck(stage),
      stage,
    );
  const connectGitHub = section.getByRole("button", {
    name: "Connect GitHub",
    exact: true,
  });
  const connectRepository = section.getByRole("button", {
    name: "Connect repository",
    exact: true,
  });
  await expect(
    section.getByRole("button", { name: "Add Folder", exact: true }),
  ).toBeEnabled();
  await expect(
    section.getByRole("button", {
      name: "Options for private-repo",
      exact: true,
    }),
  ).toBeEnabled();
  await expect(connectGitHub).toHaveCount(0);
  await expect(connectRepository).toHaveCount(0);
  await finish("capabilities");
  await expect(
    section.getByText("Checking GitHub connection…", { exact: true }),
  ).toBeAttached();
  await expect(connectGitHub).toHaveCount(0);
  await finish("status");
  await expect(connectRepository).toHaveCount(0);
  await finish("access-status");
  await expect(connectRepository).toBeEnabled();
  await expect(connectGitHub).toHaveCount(0);

  const navigation = page.getByRole("navigation", {
    name: "Settings sections",
  });
  await navigation
    .getByRole("button", { name: "Profile", exact: true })
    .click();
  await page.evaluate(() => window.repositoryControl.holdCheck("status"));
  await navigation
    .getByRole("button", { name: "General", exact: true })
    .click();
  await expect(connectRepository).toBeEnabled();
  await expect(connectGitHub).toHaveCount(0);
  await finish("status");
});

for (const width of [1160, 900])
  test(`automatic access and one connect action at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await fixture(page);
    await expect(
      panel(page).getByRole("img", { name: "GitHub access verified" }),
    ).toBeVisible();
    await expect(
      panel(page).getByRole("button", { name: "Check access", exact: true }),
    ).toHaveCount(0);
    await expect(
      page.getByRole("button", {
        name: /Reconnect GitHub|Disconnect GitHub|Configure GitHub access|Browse repositories/,
      }),
    ).toHaveCount(0);
    await expect(
      page.getByRole("button", { name: "Locate Folder for private-repo" }),
    ).toHaveCount(0);
    await capture(page, info, `repositories-after-${width}`);
    await panel(page)
      .getByRole("button", { name: "Connect", exact: true })
      .click();
    await expect(
      picker(page).getByText("/local/Orka/private-repo", { exact: false }),
    ).toBeVisible();
    await expect(
      picker(page).getByRole("textbox", { name: "Checkout folder name" }),
    ).not.toBeVisible();
    expect(
      (await calls(page)).filter((call) => call.action === "clone"),
    ).toHaveLength(0);
    const heading = await picker(page)
      .locator(".ui-modal-header h2")
      .boundingBox();
    const close = await picker(page)
      .getByRole("button", { name: "Close repository connection" })
      .boundingBox();
    expect(heading).not.toBeNull();
    expect(close).not.toBeNull();
    expect(
      Math.abs(heading!.y + heading!.height / 2 - close!.y - close!.height / 2),
    ).toBeLessThanOrEqual(1);
    await capture(page, info, `destination-after-${width}`);
    await picker(page)
      .getByRole("button", { name: "Connect repository", exact: true })
      .click();
    await expect(picker(page)).toHaveCount(0);
    await expect(panel(page).getByText("Git transfer: 45%")).toBeVisible();
    await capture(page, info, `progress-after-${width}`);
    const clone = (await calls(page)).find((call) => call.action === "clone");
    expect(clone?.input).toEqual({
      projectId: "project",
      sourceId: "source",
      directory: "/local/Orka",
      folderName: "private-repo",
    });
    expect(clone?.context).toEqual({
      user: "user",
      service: "https://test.orka",
    });
    await panel(page)
      .getByRole("button", { name: "Cancel clone for private-repo" })
      .click();
    await expect(panel(page).getByText("Clone canceled")).toBeVisible();
    expect(
      (await new AxeBuilder({ page }).include(".settings-workspace").analyze())
        .violations,
    ).toEqual([]);
    expect(
      await page
        .locator(".settings-workspace")
        .evaluate((element) => element.scrollWidth <= element.clientWidth),
    ).toBe(true);
  });

for (const width of [1160, 900])
  test(`discovery is account, repository, and one connect action at ${width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await fixture(page);
    await panel(page)
      .getByRole("button", { name: "Connect repository", exact: true })
      .click();
    await expect(
      picker(page).getByRole("combobox", { name: "GitHub account" }),
    ).toHaveText("fixtures");
    await choose(
      page,
      picker(page).getByRole("combobox", { name: "Repository", exact: true }),
      "8484",
    );
    await expect(picker(page).getByRole("combobox")).toHaveCount(2);
    await expect(
      picker(page).getByRole("button", {
        name: /Disconnect GitHub|Connect another GitHub account|Manage GitHub access/,
      }),
    ).not.toBeVisible();
    const primary = picker(page).getByRole("button", {
      name: "Connect repository",
      exact: true,
    });
    const secondary = picker(page).getByRole("button", {
      name: "Use Local Folder",
      exact: true,
    });
    const primaryBox = await primary.boundingBox();
    const secondaryBox = await secondary.boundingBox();
    expect(primaryBox).not.toBeNull();
    expect(secondaryBox).not.toBeNull();
    expect(Math.abs(primaryBox!.y - secondaryBox!.y)).toBeLessThanOrEqual(1);
    expect(secondaryBox!.x + secondaryBox!.width).toBeLessThan(primaryBox!.x);
    await capture(page, info, `discovery-after-${width}`);
    expect(
      (await new AxeBuilder({ page }).include('[role="dialog"]').analyze())
        .violations,
    ).toEqual([]);
    await picker(page)
      .getByRole("button", { name: "Connect repository", exact: true })
      .click();
    await expect(picker(page)).toHaveCount(0);
    const operations = await calls(page);
    expect(
      operations.find((call) => call.action === "add-source")?.input,
    ).toEqual({ projectId: "project", repositoryId: "8484" });
    expect(operations.find((call) => call.action === "clone")?.input).toEqual({
      projectId: "project",
      sourceId: "added",
      directory: "/local/Orka",
      folderName: "web-app",
    });
  });

test("records a confirmed clone attachment after closing repository settings", async ({
  page,
}) => {
  await fixture(page);
  await panel(page)
    .getByRole("button", { name: "Connect", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await expect(picker(page)).toHaveCount(0);
  await expect(panel(page).getByText("Git transfer: 45%")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("region", { name: "Settings", exact: true }),
  ).toHaveCount(0);
  const features = () =>
    page.evaluate(() =>
      window.repositoryUsageSignals.filter((event) =>
        event.startsWith("feature:"),
      ),
    );
  expect(await features()).toEqual([]);
  await page.evaluate(() => {
    window.repositoryControl.complete(true);
    window.repositoryControl.complete(true);
  });
  await expect.poll(features).toEqual(["feature:source_connected"]);
});

test("a failed clone retains its repository binding for retry", async ({
  page,
}) => {
  await fixture(page, { cloneFailsOnce: true });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await choose(
    page,
    picker(page).getByRole("combobox", { name: "Repository", exact: true }),
    "8484",
  );
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await expect(picker(page).getByRole("alert")).toContainText(
    "Destination already exists",
  );
  await picker(page).getByText("Change location", { exact: true }).click();
  await picker(page)
    .getByRole("textbox", { name: "Checkout folder name" })
    .fill("web-app-new");
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await expect(picker(page)).toHaveCount(0);
  expect(
    (await calls(page)).filter((call) => call.action === "add-source"),
  ).toHaveLength(1);
  expect(
    (await calls(page)).filter((call) => call.action === "clone").at(-1)?.input,
  ).toMatchObject({ sourceId: "added", folderName: "web-app-new" });
});

test("the workspace location can only change through the folder picker", async ({
  page,
}) => {
  await fixture(page, { folderSelections: [null, "/chosen/workspace/"] });
  await panel(page)
    .getByRole("button", { name: "Connect", exact: true })
    .click();
  await picker(page).getByText("Change location", { exact: true }).click();
  const chooseFolder = picker(page).getByRole("button", {
    name: "Choose folder",
    exact: true,
  });
  await expect(picker(page).getByRole("textbox")).toHaveCount(1);
  await expect(
    picker(page).getByText("/local/Orka", { exact: true }),
  ).toBeVisible();
  await chooseFolder.press("Enter");
  await expect(chooseFolder).toBeEnabled();
  await expect(
    picker(page).getByText("Clone to /local/Orka/private-repo"),
  ).toBeVisible();
  await chooseFolder.click();
  await expect(
    picker(page).getByText("/chosen/workspace/", { exact: true }),
  ).toBeVisible();
  expect(
    (await calls(page))
      .filter((call) => call.action === "plugin:dialog|open")
      .map((call) => call.input),
  ).toEqual(
    Array(2).fill({
      options: {
        directory: true,
        multiple: false,
        title: "Choose workspace location",
      },
    }),
  );
  await picker(page)
    .getByRole("textbox", { name: "Checkout folder name" })
    .fill("my-checkout");
  await expect(
    picker(page).getByText("Clone to /chosen/workspace/my-checkout"),
  ).toBeVisible();
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  expect(
    (await calls(page)).find((call) => call.action === "clone")?.input,
  ).toMatchObject({
    directory: "/chosen/workspace/",
    folderName: "my-checkout",
  });
});

test("a chosen workspace works when the default location is unavailable", async ({
  page,
}) => {
  await fixture(page, { defaultDirectoryUnavailable: true });
  await panel(page)
    .getByRole("button", { name: "Connect", exact: true })
    .click();
  const dialog = picker(page);
  const connect = dialog.getByRole("button", {
    name: "Connect repository",
    exact: true,
  });
  await expect(connect).toBeDisabled();
  await expect(
    dialog.getByText("Choose a workspace location to clone this repository."),
  ).toBeVisible();
  await dialog.getByText("Change location", { exact: true }).click();
  await dialog.getByRole("button", { name: "Choose folder" }).click();
  await connect.click();
  await expect(dialog).toBeHidden();
  expect(
    (await calls(page)).find((call) => call.action === "clone")?.input,
  ).toMatchObject({ directory: "/chosen/workspace" });
});

test("connected checkouts have no clone form or connect button", async ({
  page,
}, info) => {
  await fixture(page, { connected: true });
  await expect(panel(page).getByText("Connected on this Mac")).toBeVisible();
  await expect(
    panel(page).getByRole("button", { name: "Connect", exact: true }),
  ).toHaveCount(0);
  await expect(
    page.getByRole("textbox", { name: "Checkout folder name" }),
  ).toHaveCount(0);
  await capture(page, info, "connected-after");
  expect((await calls(page)).some((call) => call.action === "clone")).toBe(
    false,
  );
});

for (const [width, height] of [
  [1160, 800],
  [900, 640],
]) {
  test(`a GitHub checkout can start its scheduled first sync at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height });
    await fixture(page, { connected: true, firstSync: true });
    const start = panel(page).getByRole("button", {
      name: "Start syncing private-repo now",
    });
    await expect(start).toHaveText("Starts in 3 min · Sync now");
    await expect(start).toBeInViewport();
    await capture(page, info, `first-sync-checkout-${width}`);
    await start.focus();
    await start.press("Enter");
    await expect(start).toHaveCount(0);
    expect(
      (await calls(page)).find((call) => call.action === "start_source_sync")
        ?.input,
    ).toEqual({ id: "project", sourceId: "source" });
  });
}

test("disconnecting a linked checkout ignores another source's queued changes", async ({
  page,
}) => {
  await fixture(page, { connected: true, multiple: true, queued: true });
  const disconnect = page.getByRole("menuitem", {
    name: "Disconnect folder on this Mac",
    exact: true,
  });
  await panel(page)
    .getByRole("button", { name: "Options for private-repo" })
    .click();
  await expect(disconnect).toBeDisabled();
  await page.keyboard.press("Escape");
  await panel(page)
    .getByRole("button", { name: "Options for service" })
    .click();
  await disconnect.click();
  await page
    .getByRole("dialog", { name: "Disconnect folder?" })
    .getByRole("button", { name: "Disconnect folder", exact: true })
    .click();
  await expect(panel(page).getByText("Not connected on this Mac")).toHaveCount(
    1,
  );
  await expect(
    panel(page).getByText("Connected on this Mac", { exact: true }),
  ).toHaveCount(1);
});

test("missing access has one request action and contextual app help", async ({
  page,
}, info) => {
  await fixture(page, { access: "access_unavailable" });
  await expect(
    panel(page).getByRole("img", { name: "GitHub access required" }),
  ).toBeVisible();
  await expect(
    panel(page).getByRole("button", { name: "Connect", exact: true }),
  ).toHaveCount(0);
  await panel(page)
    .getByRole("button", { name: "Request access", exact: true })
    .click();
  const dialog = page.getByRole("dialog", {
    name: "Request repository access",
  });
  await dialog
    .getByRole("textbox", { name: "Reason for repository access" })
    .fill("Implement the assigned change");
  await expect(
    dialog.getByRole("button", { name: "Manage GitHub access" }),
  ).not.toBeVisible();
  await capture(page, info, "access-after");
  await dialog
    .getByRole("button", { name: "Send request", exact: true })
    .click();
  await expect(
    panel(page).getByRole("button", { name: "Request sent" }),
  ).toBeDisabled();
  expect((await calls(page)).some((call) => call.action === "clone")).toBe(
    false,
  );
  await page.evaluate(() => {
    window.repositoryControl.access("ready");
    window.dispatchEvent(new Event("focus"));
  });
  await expect(
    panel(page).getByRole("img", { name: "GitHub access verified" }),
  ).toBeVisible();
  await expect(
    panel(page).getByRole("button", { name: "Connect", exact: true }),
  ).toBeEnabled();
});

test("a clone authorization failure replaces a cached green tick with request access", async ({
  page,
}) => {
  await fixture(page);
  await panel(page)
    .getByRole("button", { name: "Connect", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await expect(panel(page).getByText("Git transfer: 45%")).toBeVisible();
  await page.evaluate(() => window.repositoryControl.revokeClone());
  await expect(
    panel(page).getByRole("button", { name: "Request access", exact: true }),
  ).toBeVisible();
  await expect(
    panel(page).getByRole("img", { name: "GitHub access verified" }),
  ).toHaveCount(0);
  expect(
    (await calls(page)).some(
      (call) => call.action === "access-status" && call.input.force === true,
    ),
  ).toBe(true);
});

test("an existing pending request is restored", async ({ page }) => {
  await fixture(page, { access: "access_unavailable", pending: true });
  await expect(
    panel(page).getByRole("button", { name: "Request sent" }),
  ).toBeDisabled();
});

test("an unavailable check never shows a green status and offers a compact retry", async ({
  page,
}) => {
  await fixture(page, { failed: true });
  await expect(
    panel(page).getByRole("img", { name: "Could not check GitHub access" }),
  ).toBeVisible();
  await page.evaluate(() => window.repositoryControl.fail(false));
  await panel(page)
    .getByRole("button", { name: "Retry access check for private-repo" })
    .click();
  await expect(
    panel(page).getByRole("img", { name: "GitHub access verified" }),
  ).toBeVisible();
});

test("accounts and paginated repository discovery retain simple selection", async ({
  page,
}) => {
  await fixture(page, { accounts: 2, pagination: true });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await choose(
    page,
    picker(page).getByRole("combobox", { name: "GitHub account" }),
    "18",
  );
  await picker(page)
    .getByRole("combobox", { name: "Repository", exact: true })
    .click();
  await expect(page.getByRole("option", { name: /team\/web-app/ })).toHaveCount(
    1,
  );
  await page.keyboard.press("Escape");
  await picker(page).getByRole("button", { name: "More repositories" }).click();
  expect(
    (await calls(page)).filter((call) => call.action === "repositories").at(-1)
      ?.input,
  ).toEqual({ installationId: "18", page: 2 });
  await picker(page)
    .getByRole("combobox", { name: "Repository", exact: true })
    .click();
  await expect(page.getByRole("option", { name: /team\/web-app/ })).toHaveCount(
    1,
  );
  await page.keyboard.press("Escape");
});

test("a long repository list stays on screen and scrolls to every repository", async ({
  page,
}) => {
  await fixture(page, { manyRepositories: 40 });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  const repository = picker(page).getByRole("combobox", {
    name: "Repository",
    exact: true,
  });
  await repository.click();
  const menu = page.getByRole("listbox");
  await expect(menu).toBeVisible();
  const box = (await menu.boundingBox())!;
  const viewport = page.viewportSize()!;
  expect(box.y).toBeGreaterThanOrEqual(0);
  expect(box.y + box.height).toBeLessThanOrEqual(viewport.height);
  const last = page.getByRole("option", {
    name: "fixtures/repo-39 · Private",
    exact: true,
  });
  await last.scrollIntoViewIfNeeded();
  await last.click();
  await expect(repository).toHaveText("fixtures/repo-39 · Private");
});

test("existing local folders can be linked without cloning again", async ({
  page,
}) => {
  await fixture(page, { connected: true, unbound: true });
  await panel(page)
    .getByRole("button", { name: "Options for private-repo" })
    .click();
  await page.getByRole("menuitem", { name: "Link GitHub repository" }).click();
  await choose(
    page,
    picker(page).getByRole("combobox", { name: "Repository", exact: true }),
    "8484",
  );
  await expect(
    picker(page).getByText("Change location", { exact: true }),
  ).toHaveCount(0);
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  const operations = await calls(page);
  expect(operations.find((call) => call.action === "bind")?.input).toEqual({
    projectId: "project",
    sourceId: "source",
    repositoryId: "8484",
    expectedRevision: 0,
  });
  expect(operations.some((call) => call.action === "clone")).toBe(false);
});

test("account controls and unlinking are tucked into explicit menus", async ({
  page,
}) => {
  await fixture(page, { connected: true });
  await expect(
    page.getByRole("menuitem", { name: "Remove GitHub link" }),
  ).toHaveCount(0);
  await panel(page)
    .getByRole("button", { name: "Options for private-repo" })
    .click();
  await page.getByRole("menuitem", { name: "Remove GitHub link" }).click();
  await expect(
    panel(page).getByRole("img", { name: "GitHub access verified" }),
  ).toHaveCount(0);
  await expect(
    panel(page).getByText("private-repo", { exact: true }),
  ).toBeVisible();
  expect(
    (await calls(page)).find((call) => call.action === "unlink")?.input,
  ).toMatchObject({ expectedRevision: 1 });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: /GitHub account options/ })
    .click();
  const accountMenu = page.getByRole("dialog", {
    name: "GitHub account options",
    exact: true,
  });
  await expect(accountMenu.getByRole("button")).toHaveText([
    "Manage GitHub access",
    "Connect another GitHub account",
    "Disconnect GitHub",
  ]);
  await expect(accountMenu.locator("button > .ui-icon > svg")).toHaveCount(3);
  await accountMenu
    .getByRole("button", { name: "Manage GitHub access" })
    .click();
  const setup = picker(page).locator(".repository-access-setup");
  await expect(setup).toHaveCSS("background-color", "rgb(18, 18, 18)");
  await expect(setup).toHaveCSS("border-top-left-radius", "12px");
  const confirm = setup.getByRole("button", { name: "I’ve configured access" });
  await expect(confirm).toHaveCSS("background-color", "rgb(28, 28, 28)");
  await confirm.click();
  await expect(setup).toHaveCount(0);
});

test("a saved checkout needing reconnection is reused without cloning", async ({
  page,
}) => {
  await fixture(page, { reconnect: true });
  await panel(page)
    .getByRole("button", { name: "Reconnect", exact: true })
    .click();
  await expect(panel(page).getByText("Connected on this Mac")).toBeVisible();
  expect((await calls(page)).some((call) => call.action === "clone")).toBe(
    false,
  );
});

test("authorization waits for access and offers a request when the repository is denied", async ({
  page,
}) => {
  await fixture(page, { github: false, access: "access_unavailable" });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await expect(
    picker(page).getByRole("button", { name: "Request access", exact: true }),
  ).toBeVisible({ timeout: 10000 });
  await expect(
    picker(page).getByRole("button", {
      name: "Connect repository",
      exact: true,
    }),
  ).toHaveCount(0);
  await picker(page)
    .getByRole("button", { name: "Request access", exact: true })
    .click();
  await expect(
    page
      .getByRole("dialog", { name: "Request repository access" })
      .getByRole("textbox", { name: "Reason for repository access" }),
  ).toBeVisible();
  expect((await calls(page)).some((call) => call.action === "clone")).toBe(
    false,
  );
});

test("GitHub authorization is shown only when needed and can be canceled", async ({
  page,
}) => {
  await fixture(page, { github: false });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await expect(picker(page).getByText("ABCD-EFGH")).toBeVisible();
  await expect(
    picker(page).getByRole("button", {
      name: "I’ve authorized GitHub",
      exact: true,
    }),
  ).toHaveClass(/ui-button--primary/);
  const surface = await picker(page).evaluate(
    (element) => getComputedStyle(element).backgroundColor,
  );
  await expect(
    picker(page).getByRole("button", { name: "Open GitHub", exact: true }),
  ).not.toHaveCSS("background-color", surface);
  await picker(page)
    .getByRole("button", { name: "Close repository connection" })
    .click();
  await expect(picker(page)).toHaveCount(0);
  expect(
    (await calls(page)).some((call) => call.action === "cancel-authorization"),
  ).toBe(true);
});

test("the GitHub device code copies exactly and can be retried after a clipboard error", async ({
  page,
}) => {
  await page.addInitScript(() => {
    let writes = 0;
    Object.defineProperty(navigator, "clipboard", {
      value: {
        writeText: async (value: string) => {
          if (++writes === 1) throw new Error("Clipboard unavailable");
          document.documentElement.dataset.clipboard = value;
        },
      },
    });
  });
  await fixture(page, { github: false });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  const copy = picker(page).getByRole("button", {
    name: "Copy code",
    exact: true,
  });
  await copy.press("Enter");
  await expect(picker(page).getByRole("alert")).toContainText(
    "Couldn’t copy code",
  );
  await expect(copy).toBeFocused();
  await copy.click();
  await expect(picker(page).getByRole("alert")).toHaveCount(0);
  await expect(
    picker(page).getByRole("status").filter({ hasText: "Code copied" }),
  ).toHaveCount(1);
  await expect(page.locator("html")).toHaveAttribute(
    "data-clipboard",
    "ABCD-EFGH",
  );
});

test("a temporary GitHub status failure retries without asking for consent again", async ({
  page,
}) => {
  await fixture(page, { statusFailsOnce: true });
  await expect(
    panel(page).getByRole("button", { name: "Connect GitHub", exact: true }),
  ).toHaveCount(0);
  await panel(page)
    .getByRole("button", { name: "Retry GitHub status", exact: true })
    .click();
  await panel(page)
    .getByRole("button", { name: "Connect", exact: true })
    .click();
  await expect(
    picker(page).getByRole("button", {
      name: "Connect repository",
      exact: true,
    }),
  ).toBeEnabled();
  expect((await calls(page)).some((call) => call.action === "begin")).toBe(
    false,
  );
});

test("the project reconnect action opens GitHub authorization for the affected source", async ({
  page,
}) => {
  await fixture(page, { multiple: true, reconnectSource: "source-two" });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await expect(
    picker(page).getByRole("button", { name: "Connect GitHub", exact: true }),
  ).toBeVisible();
});

test("missing repositories refresh automatically after GitHub approval", async ({
  page,
}) => {
  await fixture(page, { accounts: 0 });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Manage GitHub access", exact: true })
    .click();
  await page.evaluate(() => {
    window.repositoryControl.install();
    window.dispatchEvent(new Event("focus"));
  });
  await expect(
    picker(page).getByRole("combobox", { name: "GitHub account" }),
  ).toHaveText("fixtures");
  await picker(page)
    .getByRole("combobox", { name: "Repository", exact: true })
    .click();
  await expect(
    page.getByRole("option", { name: /fixtures\/web-app/ }),
  ).toHaveCount(1);
  await page.keyboard.press("Escape");
});

test("project creation moves directly into repository selection", async ({
  page,
}, info) => {
  await fixture(page);
  await page.getByRole("button", { name: "Add project", exact: true }).click();
  const create = page.getByRole("dialog", {
    name: "Create project",
    exact: true,
  });
  await expect(
    create
      .getByRole("group", { name: "Repository source" })
      .getByRole("button", { name: "GitHub repository", exact: true }),
  ).toHaveAttribute("aria-pressed", "true");
  await create
    .getByRole("textbox", { name: "Project name", exact: true })
    .fill("New product");
  await create
    .getByRole("button", { name: "Create project", exact: true })
    .click();
  await expect(
    picker(page).getByRole("combobox", { name: "GitHub account" }),
  ).toHaveText("fixtures");
  await choose(
    page,
    picker(page).getByRole("combobox", { name: "Repository", exact: true }),
    "8484",
  );
  await capture(page, info, "project-setup-after");
});

test("joining a multi-repository project connects its existing sources", async ({
  page,
}) => {
  await fixture(page, { multiple: true });
  await page.getByRole("button", { name: "Join project", exact: true }).click();
  const join = page.getByRole("dialog", { name: "Join project", exact: true });
  await join
    .getByRole("textbox", { name: "Invite link or token" })
    .fill("a".repeat(48));
  await join.getByRole("button", { name: "Join project", exact: true }).click();
  const setup = page.getByRole("dialog", {
    name: "Connect project repositories",
    exact: true,
  });
  await expect(
    setup.getByRole("button", { name: "Connect", exact: true }),
  ).toHaveCount(2);
  await expect(
    setup.getByRole("button", { name: "Connect repository", exact: true }),
  ).toHaveCount(0);
  await setup
    .getByRole("button", { name: "Connect", exact: true })
    .first()
    .click();
  await expect(picker(page).getByRole("combobox")).toHaveCount(0);
  await expect(
    picker(page).getByRole("button", {
      name: "Connect repository",
      exact: true,
    }),
  ).toBeEnabled();
});

test("interrupted completed checkouts offer finish connecting without another clone", async ({
  page,
}) => {
  await fixture(page, { interrupted: true });
  await panel(page).getByRole("button", { name: "Finish connecting" }).click();
  await expect(panel(page).getByText("Connected on this Mac")).toBeVisible();
  expect((await calls(page)).some((call) => call.action === "clone")).toBe(
    false,
  );
});

test("disabled integration keeps ordinary local folder setup", async ({
  page,
}) => {
  await fixture(page, { enabled: false });
  await expect(panel(page)).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Locate Folder for private-repo" }),
  ).toBeVisible();
});

for (const size of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`first-run repository setup keeps its shell and picker at ${size.width}`, async ({
    page,
  }, info) => {
    await page.setViewportSize(size);
    await fixture(page, { onboarding: true, empty: true });
    await page
      .getByRole("button", { name: "Connect a GitHub repository" })
      .click();
    await expect(picker(page)).toBeVisible();
    await expect(
      picker(page).getByRole("combobox", { name: "GitHub account" }),
    ).toHaveText("fixtures");
    await expect(
      picker(page).getByRole("combobox", { name: "Repository", exact: true }),
    ).toBeVisible();
    await picker(page)
      .getByRole("button", { name: "Close repository connection" })
      .click();
    await expect(page.getByRole("main")).toHaveCount(1);
    await expect(
      page.getByRole("list", { name: "Onboarding steps" }),
    ).toBeVisible();
    await expect(
      page.locator('.onboarding-flow__sidebar li[aria-current="step"]'),
    ).toContainText("Add your projects");
    await expect(
      page.locator(".onboarding-flow__steps-progress"),
    ).toBeVisible();
    await expect(
      page.locator(".onboarding-flow__illustration img"),
    ).toBeVisible();
    await expect(
      page.getByRole("heading", { name: "Connect a repository", exact: true }),
    ).toBeVisible();
    const setup = page.getByRole("region", { name: "Repository setup" });
    const canvas = await page.locator(".onboarding-flow__canvas").boundingBox();
    const setupBounds = await setup.boundingBox();
    expect(
      Math.abs(
        setupBounds!.x +
          setupBounds!.width / 2 -
          (canvas!.x + canvas!.width / 2),
      ),
    ).toBeLessThan(1);
    await expect(
      setup.getByRole("button", { name: "Open Orka", exact: true }),
    ).toBeInViewport();
    await page.screenshot({
      path: info.outputPath(`repository-shell-${size.width}.png`),
    });
    await setup
      .getByRole("combobox", { name: "Orka project" })
      .selectOption("");
    await expect(
      setup.getByRole("textbox", { name: "Project name", exact: true }),
    ).toBeVisible();
    await expect(setup.getByRole("combobox", { name: /sharing$/ })).toHaveCount(
      4,
    );
    await setup.getByRole("button", { name: "Back", exact: true }).click();
    await expect(
      page.getByRole("heading", { name: "Add Project", exact: true }),
    ).toBeFocused();
    await page
      .getByRole("button", { name: "Connect a GitHub repository" })
      .click();
    await picker(page)
      .getByRole("button", { name: "Close repository connection" })
      .click();
    await page.getByRole("button", { name: "Open Orka", exact: true }).click();
    await expect(
      page.getByRole("button", { name: "Settings", exact: true }),
    ).toBeVisible();
  });
}

test("request review still records coordination without granting GitHub access", async ({
  page,
}) => {
  await fixture(page);
  await page
    .getByRole("region", { name: "Settings", exact: true })
    .getByRole("button", { name: "Members", exact: true })
    .click();
  const requests = page.getByRole("region", {
    name: "Repository access requests",
  });
  await expect(
    requests.getByRole("button", { name: "Update request", exact: true }),
  ).toBeDisabled();
  await expect(
    requests.getByText("Required when updating the request.", { exact: true }),
  ).toBeVisible();
  await requests
    .getByRole("textbox", { name: "Review note for fixture-member" })
    .fill("Administrator will add you to the team");
  const before = (await calls(page)).filter(
    (call) => call.action === "open-github",
  ).length;
  await requests
    .getByRole("button", { name: "Update request", exact: true })
    .click();
  await expect(
    requests.getByText("Status: Waiting on GitHub", { exact: true }),
  ).toBeVisible();
  expect(
    (await calls(page)).filter((call) => call.action === "open-github"),
  ).toHaveLength(before);
  await requests
    .getByRole("combobox", {
      name: "Request status for fixture-member",
      exact: true,
    })
    .click();
  await page
    .getByRole("option", { name: "Invitation sent", exact: true })
    .click();
  await requests
    .getByRole("button", { name: "Update request", exact: true })
    .click();
  expect(
    (await calls(page)).filter((call) => call.action === "review").at(-1)
      ?.input,
  ).toMatchObject({
    status: "invitation_pending",
    note: "Administrator will add you to the team",
  });
  await expect(
    requests.getByRole("button", { name: /Approve|Grant access/ }),
  ).toHaveCount(0);
});

test("one authorization updates the account after a delayed status response", async ({
  page,
}) => {
  await fixture(page, { github: false, delayedAuthStatus: true });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await expect(
    picker(page).getByText("@fixture-owner", { exact: true }),
  ).toBeVisible({ timeout: 10000 });
  expect(
    (await calls(page)).filter((call) => call.action === "begin"),
  ).toHaveLength(1);
});

test("a temporary polling failure retains the same authorization and recovers", async ({
  page,
}) => {
  await fixture(page, {
    github: false,
    pollFailsOnce: true,
    delayedAuthStatus: true,
  });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await expect(picker(page).getByRole("alert")).toContainText(
    "Temporary network failure",
    { timeout: 10000 },
  );
  await expect(picker(page).getByText("ABCD-EFGH")).toBeVisible();
  await expect(
    picker(page).getByText("GitHub connected", { exact: true }),
  ).toBeVisible({ timeout: 10000 });
  expect(
    (await calls(page)).filter((call) => call.action === "begin"),
  ).toHaveLength(1);
});

test("first authorization opens repository access and refreshes on return", async ({
  page,
}) => {
  await fixture(page, { github: false, accounts: 0 });
  await panel(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await picker(page)
    .getByRole("button", { name: "Connect GitHub", exact: true })
    .click();
  await expect
    .poll(
      async () =>
        (await calls(page)).filter(
          (call) =>
            call.action === "open-github" &&
            String(call.input.url).endsWith("/installations/new"),
        ).length,
      { timeout: 10000 },
    )
    .toBe(1);
  await expect(
    picker(page).getByText(
      "Choose repository access on GitHub, then return to Orka.",
    ),
  ).toBeVisible();
  await page.evaluate(() => {
    window.repositoryControl.install();
    window.dispatchEvent(new Event("focus"));
  });
  await expect(
    picker(page).getByText(
      "Choose repository access on GitHub, then return to Orka.",
    ),
  ).toHaveCount(0);
  expect(
    (await calls(page)).filter((call) => call.action === "begin"),
  ).toHaveLength(1);
});

test("discovery reuses an existing matching local checkout", async ({
  page,
}) => {
  await fixture(page, { connected: true, unbound: true, localMatch: true });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await choose(
    page,
    picker(page).getByRole("combobox", { name: "Repository", exact: true }),
    "8484",
  );
  await expect(
    picker(page).getByText(
      "Your existing folder will be linked to GitHub. No clone is needed.",
    ),
  ).toBeVisible();
  await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  await expect(picker(page)).toHaveCount(0);
  const operations = await calls(page);
  expect(
    operations.find((call) => call.action === "bind")?.input,
  ).toMatchObject({ sourceId: "source", repositoryId: "8484" });
  expect(
    operations.filter((call) => ["clone", "add-source"].includes(call.action)),
  ).toHaveLength(0);
});

test("choosing another repository clears a previous folder-matching error", async ({
  page,
}) => {
  await fixture(page, { matchingFailsOnce: true });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  const repository = picker(page).getByRole("combobox", {
    name: "Repository",
    exact: true,
  });
  await choose(page, repository, "8484");
  const error = picker(page).getByRole("alert");
  await expect(error).toContainText("More than one connected folder");
  const errorBox = await error.boundingBox();
  const connectBox = await picker(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .boundingBox();
  expect(errorBox!.y + errorBox!.height).toBeLessThanOrEqual(connectBox!.y);
  expect(
    await error.evaluate((node) => node.scrollHeight - node.clientHeight),
  ).toBeLessThanOrEqual(1);
  await expect(
    picker(page).getByRole("button", {
      name: "Connect repository",
      exact: true,
    }),
  ).toBeDisabled();
  await choose(page, repository, "9999");
  await expect(picker(page).getByRole("alert")).toHaveCount(0);
  await expect(
    picker(page).getByRole("button", {
      name: "Connect repository",
      exact: true,
    }),
  ).toBeEnabled();
});

test("repository menus support keyboard selection and return focus", async ({
  page,
}) => {
  await fixture(page, { accounts: 2 });
  await panel(page)
    .getByRole("button", { name: "Connect repository", exact: true })
    .click();
  const account = picker(page).getByRole("combobox", {
    name: "GitHub account",
  });
  await expect(account).toHaveText("fixtures");
  await account.focus();
  await page.keyboard.press("ArrowDown");
  await expect(
    page.getByRole("option", { name: "fixtures", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("End");
  await expect(
    page.getByRole("option", { name: "team", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(account).toHaveText("team");
  await expect(account).toBeFocused();
  const repository = picker(page).getByRole("combobox", {
    name: "Repository",
    exact: true,
  });
  await repository.focus();
  await page.keyboard.press("Enter");
  await expect(
    page.getByRole("option", { name: "team/web-app · Private", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(repository).toBeFocused();
});

test("linked source context and ellipsis menus share actions and open the correct GitHub repository", async ({
  page,
}) => {
  await fixture(page, { connected: true });
  const source = panel(page).locator(".repository-card-row");
  await source.click({ button: "right" });
  const menu = page.getByRole("menu", {
    name: "Options for private-repo",
    exact: true,
  });
  const contextActions = await menu.getByRole("menuitem").allTextContents();
  await expect(
    menu.getByRole("menuitem", { name: "Show in Finder", exact: true }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await panel(page)
    .getByRole("button", { name: "Options for private-repo", exact: true })
    .click();
  expect(await menu.getByRole("menuitem").allTextContents()).toEqual(
    contextActions,
  );
  await menu
    .getByRole("menuitem", { name: "Open repository on GitHub", exact: true })
    .click();
  expect(
    (await calls(page)).find((call) => call.action === "open-github")?.input,
  ).toEqual({ url: "https://github.com/fixtures/private-repo" });
});
