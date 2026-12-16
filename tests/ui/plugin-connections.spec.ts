import { expect, test, type Locator, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import type { PluginUpdateStatus } from "../../apps/mac/src/components/settings/settings-plugin-updates.js";
import { settingsCalls, settingsFixture } from "./fixtures/settings.js";
import { settled } from "./fixtures/preview-card.js";
import { join } from "node:path";

async function capture(page: Page, state: string) {
  const directory = process.env.ORKA_CAPTURE_DIR;
  const helper = process.env.ORKA_CAPTURE_HELPER;
  if (!directory || !helper) return;
  const revision = process.env.ORKA_CAPTURE_REVISION ?? "";
  const side = process.env.ORKA_CAPTURE_SIDE ?? "";
  const { capturePage } = await import(helper);
  await capturePage(page, {
    path: join(
      directory,
      `desktop-${side}-${revision.slice(0, 12)}-${state}.png`,
    ),
    side,
    revision,
    surface: "desktop",
    state,
    fixture: "synthetic-settings-v1",
    theme: (await page.evaluate(
      () => matchMedia("(prefers-color-scheme: light)").matches,
    ))
      ? "desktop-light"
      : "desktop-dark",
    expectedVisible: [
      state.startsWith("consent") || state === "first-connection"
        ? ".plugin-authorization"
        : state === "startup"
          ? '.sidebar-bottom button[aria-label="Settings"]'
          : state === "reconnect-toast"
            ? "[data-orka-toast]"
            : ".settings-panel",
    ],
  });
}

const openConnection = async (page: Page) => {
  await page.evaluate(() => {
    (window as any).settingsControls.pluginRequestId = "fixture-request";
  });
  await page.getByRole("button", { name: "Connections", exact: true }).click();
  await page
    .getByRole("button", { name: "Review request", exact: true })
    .click();
  return page.getByRole("dialog", {
    name: "Connect to Thencee",
    exact: true,
  });
};

test("desktop consent includes product feedback by default", async ({
  page,
}, info) => {
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await settingsFixture(page);
  await capture(page, "settings");
  const dialog = await openConnection(page);
  await expect(
    dialog.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  await expect(
    dialog.getByText("Fixture Assistant", { exact: false }),
  ).toBeVisible();
  await expect(
    dialog.getByText(
      /Read project context and Inbox messages.*send product feedback to Thencee administrators/,
    ),
  ).toBeVisible();
  await expect(dialog.locator(".connector-client-tile img")).toHaveAttribute(
    "src",
    "/connector-consent/plug.png",
  );
  await expect(
    dialog.getByRole("button", { name: "Advanced permissions" }),
  ).toHaveAttribute("aria-expanded", "false");
  await expect(dialog.getByRole("checkbox")).toHaveCount(0);
  await page.screenshot({
    path: info.outputPath("desktop-consent.png"),
    animations: "disabled",
  });
  await capture(page, "consent");
  const consentHeight = await dialog.evaluate(
    (element) => element.clientHeight,
  );
  await dialog
    .getByRole("button", { name: "Allow connection", exact: true })
    .click();
  const confirmation = page.getByRole("dialog", {
    name: "Connection approved",
  });
  await expect(confirmation.getByRole("status")).toHaveText(
    "Return to your assistant to use Thencee.",
  );
  expect(
    await confirmation.evaluate((element) => element.clientHeight),
  ).toBeLessThan(consentHeight / 2);
  const done = confirmation.getByRole("button", { name: "Done", exact: true });
  await expect(done).toBeFocused();
  await capture(page, "consent-approved");
  expect(
    (await settingsCalls(page)).find(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "approve",
    )?.args,
  ).toEqual({
    operation: "approve",
    input: {
      requestId: "fixture-request",
      scopes: [
        "orka.read",
        "orka.write",
        "orka.manage",
        "orka.open_session",
        "orka.inbox",
        "orka.feedback",
      ],
    },
  });
  await done.press("Enter");
  await expect(confirmation).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "cancel",
    ),
  ).toHaveLength(0);
});

test("browser handoff permissions require individual consent", async ({
  page,
}) => {
  await settingsFixture(page);
  const dialog = await openConnection(page);
  const advanced = dialog.getByRole("button", { name: "Advanced permissions" });
  await advanced.click();
  const discover = dialog.getByRole("checkbox", {
    name: /^List browser handoffs/,
  });
  const publish = dialog.getByRole("checkbox", {
    name: /^Publish a browser handoff/,
  });
  await expect(discover).not.toBeChecked();
  await expect(publish).not.toBeChecked();
  await discover.check();
  await expect(publish).not.toBeChecked();
  await page.keyboard.press("Escape");
  await expect(
    dialog.getByText(/Read .*browser handoff details/),
  ).toBeVisible();
  await dialog.getByRole("button", { name: "Allow connection" }).click();
  await expect(
    page.getByRole("dialog", { name: "Connection approved" }),
  ).toBeVisible();
  const approval = (await settingsCalls(page)).find(
    ({ command, args }) =>
      command === "plugin_authorization" && args.operation === "approve",
  );
  expect(approval?.args.input).toMatchObject({
    scopes: expect.arrayContaining(["orka.handoffs.read"]),
  });
  expect(approval?.args.input).not.toMatchObject({
    scopes: expect.arrayContaining(["orka.handoffs.create"]),
  });
});

test("consent remains fixed while loading and fits a compact window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await settingsFixture(page, { pluginDelay: 1200 });
  const dialog = await openConnection(page);
  await expect(dialog.getByRole("status")).toHaveText(
    "Checking connection request…",
  );
  const initial = await dialog.boundingBox();
  const initialActions = await dialog.locator("footer").boundingBox();
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeEnabled();
  expect(await dialog.boundingBox()).toEqual(initial);
  expect(await dialog.locator("footer").boundingBox()).toEqual(initialActions);
  await expect(
    dialog.getByRole("button", { name: "Close connection" }),
  ).toBeInViewport();
  const advanced = dialog.getByRole("button", { name: "Advanced permissions" });
  const triggerBox = await advanced.boundingBox();
  await advanced.click();
  const panel = dialog.getByRole("dialog", { name: "Advanced permissions" });
  await expect(
    panel.getByRole("button", { name: "Close permissions" }),
  ).toBeFocused();
  await expect(panel).toBeInViewport({ ratio: 1 });
  await expect(panel.getByRole("checkbox").last()).toBeInViewport({ ratio: 1 });
  const panelBox = await panel.boundingBox();
  expect(panelBox!.y + panelBox!.height).toBeLessThan(triggerBox!.y);
  expect(await dialog.boundingBox()).toEqual(initial);
  expect(await dialog.locator("footer").boundingBox()).toEqual(initialActions);
  await capture(page, "consent-compact-advanced");
  await page.keyboard.press("Escape");
  await expect(panel).toHaveCount(0);
  await expect(advanced).toBeFocused();
  await expect(dialog).toBeVisible();
  await advanced.click();
  await panel.getByRole("button", { name: "Close permissions" }).click();
  await expect(panel).toHaveCount(0);
  await expect(advanced).toBeFocused();
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeInViewport({ ratio: 1 });
  await dialog.getByRole("region", { name: "Connection details" }).focus();
  await page.keyboard.press("End");
  await expect(dialog.locator(".connector-consent-note")).toBeInViewport({
    ratio: 1,
  });
  await advanced.click();
  await expect(panel).toBeVisible();
  await dialog.locator(".connector-consent-note").click();
  await expect(panel).toHaveCount(0);
  expect(await dialog.locator("footer").boundingBox()).toEqual(initialActions);
  const accessibility = await new AxeBuilder({ page })
    .include(".plugin-authorization")
    .analyze();
  expect(accessibility.violations).toEqual([]);
  await dialog.getByRole("button", { name: "Cancel", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  expect(
    (await settingsCalls(page)).find(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "cancel",
    )?.args.input,
  ).toEqual({ requestId: "fixture-request" });
});

test("a verified first connection opens consent from Home", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ colorScheme: "light", reducedMotion: "reduce" });
  await settingsFixture(page, {
    openSettings: false,
    pluginRequestId: "fixture-request",
    pluginFirstConnection: true,
    pluginClientName: "Codex",
    pluginRemembered: true,
  });
  const dialog = page.getByRole("dialog", { name: "Connect to Thencee" });
  await expect(
    dialog.getByRole("heading", { name: "Connect Codex", exact: true }),
  ).toBeVisible();
  await expect(dialog.locator(".connector-client-tile img")).toHaveAttribute(
    "src",
    "/connector-consent/codex.png",
  );
  await expect(dialog).toHaveCSS("color-scheme", "light");
  await expect(
    dialog.getByRole("button", { name: "Allow connection" }),
  ).toBeEnabled();
  await capture(page, "first-connection");
  expect(
    (await settingsCalls(page)).find(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "preview",
    )?.args.input,
  ).toEqual({ requestId: "fixture-request", automatic: true });
  await dialog.getByRole("button", { name: "Allow connection" }).click();
  const confirmation = page.getByRole("dialog", {
    name: "Connection approved",
  });
  await expect(confirmation).toBeInViewport({ ratio: 1 });
  await expect(confirmation).toHaveCSS("color-scheme", "light");
  await capture(page, "consent-approved-first-connection");
  await confirmation.getByRole("button", { name: "Close connection" }).click();
  await expect(confirmation).toHaveCount(0);
  await expect(
    page.getByRole("region", { name: "Settings", exact: true }),
  ).toHaveCount(0);
  await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
});

for (const previewBusy of [false, true]) {
  test(`automatic consent closes when the assistant leaves ${previewBusy ? "before preview" : "during review"}`, async ({
    page,
  }) => {
    await settingsFixture(page, {
      openSettings: false,
      pluginRequestId: "fixture-request",
      pluginFirstConnection: true,
      pluginError: previewBusy
        ? "A sync or project operation is in progress."
        : undefined,
    });
    const dialog = page.getByRole("dialog", { name: "Connect to Thencee" });
    if (previewBusy)
      await expect(dialog.getByRole("alert")).toContainText(
        "A sync or project operation",
      );
    else
      await expect(
        dialog.getByRole("button", { name: "Allow connection" }),
      ).toBeEnabled();
    await page.evaluate(() => {
      (window as any).settingsControls.pluginRequestId = "";
    });
    await expect(dialog).toHaveCount(0);
    await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
  });
}

test("a failed reconnect shows a quiet bottom-right toast with a Connections action", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  await settingsFixture(page, {
    openSettings: false,
    pluginClientName: "Claude Code",
    pluginRemembered: true,
  });
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  await settings.focus();
  await expect(settings).toBeFocused();
  await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
  await page.evaluate(() => {
    const controls = (window as any).settingsControls;
    controls.pluginRequestId = "fixture-request";
    controls.pluginReconnectNotice = "Claude Code";
  });
  const toast = page.locator("[data-orka-toast]");
  await expect(toast.getByRole("status")).toHaveText(
    "Claude Code couldn’t reconnect to Thencee",
  );
  await expect(toast.getByRole("alert")).toHaveCount(0);
  await expect(settings).toBeFocused();
  await expect(
    page.getByRole("dialog", { name: "Connect to Thencee" }),
  ).toHaveCount(0);
  await expect
    .poll(async () => {
      const bounds = await toast.boundingBox();
      return (
        bounds && [
          Math.round(bounds.x + bounds.width),
          Math.round(bounds.y + bounds.height),
        ]
      );
    })
    .toEqual([876, 616]);
  await capture(page, "reconnect-toast");
  await toast.getByRole("button", { name: "Connections" }).click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(
    panel.getByRole("button", { name: "Review request" }),
  ).toBeVisible();
  await expect(
    page.getByRole("dialog", { name: "Connect to Thencee" }),
  ).toHaveCount(0);
});

const antigravitySignOut =
  "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.";

/** What signing in as another account leaves, as the native side records it. */
const leaveSignOuts = (page: Page, hosts: string[]) =>
  page.evaluate((hosts) => {
    const controls = (window as any).settingsControls;
    controls.pluginUpdateStatus.signOuts = hosts;
    controls.pluginSignOutNotice = "fixture-sign-outs";
  }, hosts);

const reportedNotices = async (page: Page) =>
  (await settingsCalls(page))
    .filter(
      ({ command, args }) =>
        command === "plugin_connection_attention" && args.reportedNotice,
    )
    .map(({ args }) => args.reportedNotice);

test("assistants a change left to sign out are named once, with a Connections action", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await settingsFixture(page, { openSettings: false });
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  await settings.focus();
  await expect(settings).toBeFocused();
  await leaveSignOuts(page, ["claude", "antigravity"]);
  const toast = page.locator("[data-orka-toast]");
  await expect(toast.getByRole("status")).toHaveText(
    "Sign Claude Code and Antigravity out of Thencee",
  );
  await expect(toast.getByRole("alert")).toHaveCount(0);
  await expect(settings).toBeFocused();
  await expect
    .poll(async () => {
      const bounds = await toast.boundingBox();
      return (
        bounds && [
          Math.round(bounds.x + bounds.width),
          Math.round(bounds.y + bounds.height),
        ]
      );
    })
    .toEqual([1136, 776]);
  // It counts as shown once it closes, not while it shows.
  expect(await reportedNotices(page)).toEqual([]);
  await toast.getByRole("button", { name: "Connections" }).click();
  await expect.poll(() => reportedNotices(page)).toEqual(["fixture-sign-outs"]);
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(
    panel.getByText("Couldn’t sign Claude Code out of Thencee."),
  ).toBeInViewport();
  await expect(panel.getByText(antigravitySignOut)).toBeInViewport();
  await page.waitForTimeout(1300);
  await expect(toast).toHaveCount(0);
});

const reconnectsCounted = async (page: Page) =>
  (await settingsCalls(page))
    .filter(({ command }) => command === "record_desktop_usage")
    .flatMap(({ args }) => args.events)
    .filter((event) => event === "connector_reconnect_failed").length;

for (const notice of [
  {
    kind: "sign-out",
    named: "Sign Antigravity out of Thencee",
    id: "fixture-sign-outs",
    counted: 0,
    leave: (page: Page) => leaveSignOuts(page, ["antigravity"]),
  },
  {
    kind: "reconnect",
    named: "Claude Code couldn’t reconnect to Thencee",
    id: "fixture-connection",
    counted: 1,
    leave: (page: Page) =>
      page.evaluate(() => {
        (window as any).settingsControls.pluginReconnectNotice = "Claude Code";
      }),
  },
]) {
  test(`a ${notice.kind} notice a project switch clears before it closes shows again`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    await settingsFixture(page, { openSettings: false });
    await notice.leave(page);
    const toast = page.locator("[data-orka-toast]");
    await expect(toast.getByRole("status")).toHaveText(notice.named);
    const first = await toast.elementHandle();
    await page
      .getByRole("combobox", { name: "Select project", exact: true })
      .click();
    await page
      .getByRole("listbox", { name: "Projects", exact: true })
      .getByRole("option", { name: "Website" })
      .click();
    await expect
      .poll(() => first.evaluate((node) => node.isConnected))
      .toBe(false);
    await expect(toast.getByRole("status")).toHaveText(notice.named);
    expect(await reportedNotices(page)).toEqual([]);
    await page.keyboard.press("Escape");
    await expect(toast).toHaveCount(0);
    await expect.poll(() => reportedNotices(page)).toEqual([notice.id]);
    await expect.poll(() => reconnectsCounted(page)).toBe(notice.counted);
    await page.waitForTimeout(1500);
    await expect(toast).toHaveCount(0);
    expect(await reconnectsCounted(page)).toBe(notice.counted);
  });
}

test("a notice closed twice while it fades reports once", async ({ page }) => {
  await settingsFixture(page, { openSettings: false });
  await leaveSignOuts(page, ["antigravity"]);
  const toast = page.locator("[data-orka-toast]");
  await expect(toast.getByRole("status")).toHaveText(
    "Sign Antigravity out of Thencee",
  );
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(toast).toHaveCount(0);
  expect(await reportedNotices(page)).toEqual(["fixture-sign-outs"]);
});

test("Connections from a notice with nothing left to sign out doesn't scroll a later visit", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const settings = await settingsFixture(page, { openSettings: false });
  await leaveSignOuts(page, ["antigravity"]);
  const toast = page.locator("[data-orka-toast]");
  await expect(toast.getByRole("status")).toHaveText(
    "Sign Antigravity out of Thencee",
  );
  // Done elsewhere while the notice shows leaves nothing to scroll to.
  await page.evaluate(() => {
    (window as any).settingsControls.pluginUpdateStatus.signOuts = [];
  });
  await toast.getByRole("button", { name: "Connections" }).click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(
    panel.getByRole("heading", { name: "Connections" }),
  ).toBeVisible();
  await expect(panel.getByText(antigravitySignOut)).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await page.evaluate(() => {
    (window as any).settingsControls.pluginUpdateStatus.signOuts = [
      "antigravity",
    ];
  });
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  await expect(panel.getByText(antigravitySignOut)).toBeAttached();
  await page.waitForTimeout(300);
  expect(await panel.evaluate((node) => node.scrollTop)).toBe(0);
});

for (const change of ["Sign out", "Switch service"] as const) {
  test(`after ${change}, the sign-in screen names the assistants left to sign out and opens Connections`, async ({
    page,
  }) => {
    await page.emulateMedia({ reducedMotion: "reduce" });
    const settings = await settingsFixture(page, {
      pluginSignOutsLeft: ["antigravity"],
    });
    const button = (name: string) =>
      settings.getByRole("button", { name, exact: true });
    await button("Profile").click();
    if (change === "Sign out") {
      await button("Sign out").click();
      await page
        .getByRole("dialog", { name: "Sign out?", exact: true })
        .getByRole("button", { name: "Sign out", exact: true })
        .click();
    } else {
      await button("Move to self-hosted").click();
      await button("Self-hosted").click();
      await settings
        .getByRole("textbox", { name: "Self-hosted service URL", exact: true })
        .fill("https://other.orka");
      await button("Review change").click();
      await button("Switch service and sign in").click();
    }
    await expect(
      page.getByRole("heading", { name: "Sign in to Thencee" }),
    ).toBeVisible();
    const toast = page.locator("[data-orka-toast]");
    await expect(toast.getByRole("status")).toHaveText(
      "Sign Antigravity out of Thencee",
    );
    const connections = toast.getByRole("button", { name: "Connections" });
    await expect(connections).not.toBeFocused();
    await connections.click();
    const dialog = page.getByRole("dialog", {
      name: "Connections",
      exact: true,
    });
    await expect(dialog.getByText(antigravitySignOut)).toBeInViewport();
    await dialog.getByRole("button", { name: "Done", exact: true }).click();
    await expect(dialog).toHaveCount(0);
    expect(await reportedNotices(page)).toEqual(["fixture-sign-outs-1"]);
    // Antigravity is still listed, and the notice doesn't come back.
    await page.waitForTimeout(1300);
    await expect(toast).toHaveCount(0);
  });
}

test("requests stay in Settings and an expired request closes quietly", async ({
  page,
}) => {
  await settingsFixture(page, {
    openSettings: false,
    pluginRequestId: "fixture-request",
  });
  await expect(
    page.getByRole("button", { name: "Settings", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("dialog", { name: "Connect to Thencee" }),
  ).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      ({ command }) => command === "plugin_authorization",
    ),
  ).toHaveLength(0);
  await capture(page, "startup");
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page.getByRole("button", { name: "Connections", exact: true }).click();
  const review = page.getByRole("button", {
    name: "Review request",
    exact: true,
  });
  await expect(review).toBeVisible();
  await capture(page, "pending");
  await review.click();
  const dialog = page.getByRole("dialog", { name: "Connect to Thencee" });
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeEnabled();
  await page.evaluate(() => {
    (window as any).settingsControls.pluginRequestId = "";
  });
  await dialog
    .getByRole("button", { name: "Allow connection", exact: true })
    .click();
  await expect(dialog).toHaveCount(0);
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(panel.getByRole("status")).toHaveText("Not connected");
  await expect(panel.getByRole("alert")).toHaveCount(0);
});

test("a transient preview failure can retry a fresh native review", async ({
  page,
}) => {
  await settingsFixture(page, {
    pluginError: "Another Thencee operation is in progress. Try again.",
  });
  const dialog = await openConnection(page);
  await expect(dialog.getByRole("alert")).toContainText(
    "Another Thencee operation",
  );
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeDisabled();
  await page.evaluate(() => {
    (window as any).settingsControls.pluginError = "";
  });
  await dialog
    .getByRole("button", { name: "Retry connection", exact: true })
    .click();
  await expect(
    dialog.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeEnabled();
  expect(
    (await settingsCalls(page)).filter(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "preview",
    ),
  ).toHaveLength(2);
  expect(
    (await settingsCalls(page)).filter(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "approve",
    ),
  ).toHaveLength(0);
});

test("a changed workspace cannot approve the identity shown before the change", async ({
  page,
}) => {
  await settingsFixture(page);
  const dialog = await openConnection(page);
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeEnabled();
  await page.evaluate(() => {
    (window as any).settingsState.user = "different-account";
    (window as any).settingsEmit("workspace-changed", null);
  });
  await expect(dialog).toHaveCount(0, { timeout: 15000 });
  expect(
    (await settingsCalls(page)).filter(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "approve",
    ),
  ).toHaveLength(0);
});

test("connections show reconnect instructions and refresh recorded approval", async ({
  page,
}, info) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, { noProjects: true });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(panel.getByText("Not connected", { exact: true })).toBeVisible();
  await page.evaluate(() => {
    (window as any).settingsControls.pluginState = "reconnect_required";
  });
  await panel
    .getByRole("button", { name: "Check connection", exact: true })
    .click();
  await expect(panel.getByRole("status")).toHaveText(
    "Connection checked. Reconnect required",
  );
  await expect(
    panel.getByText(/Approve requests from the local connector here\./),
  ).toBeVisible();
  await page.screenshot({
    path: info.outputPath("desktop-reconnect.png"),
    animations: "disabled",
  });
  await capture(page, "reconnect");
  await page.evaluate(() => {
    (window as any).settingsControls.pluginState = "linked";
  });
  await panel
    .getByRole("button", { name: "Check connection", exact: true })
    .click();
  await expect(panel.getByRole("status")).toHaveText(
    "Connection checked. Approved on this Mac",
  );
  expect(
    (
      await new AxeBuilder({ page })
        .include('.settings-panel[data-section="connections"]')
        .analyze()
    ).violations,
  ).toEqual([]);
});

// Desktop reports always list OpenCode, Pi and Antigravity; most of these
// tests run without them.
const pluginReport = (
  ...hosts: PluginUpdateStatus["hosts"]
): PluginUpdateStatus => ({
  bundledVersion: "0.3.3",
  hosts: [
    ...hosts,
    ...(["opencode", "pi", "antigravity"] as const)
      .filter((host) => !hosts.some((entry) => entry.host === host))
      .map((host) => ({
        host,
        status: "unavailable" as const,
        installedVersion: null,
      })),
  ],
});
const outdatedPlugins = pluginReport(
  { host: "codex", status: "update_available", installedVersion: "0.3.0" },
  { host: "claude", status: "update_available", installedVersion: "0.3.2" },
);

test("can install a missing plugin and still update the other host", async ({
  page,
}) => {
  const [first, second] = outdatedPlugins.hosts;
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { ...first, status: "not_installed", installedVersion: null },
        second,
      ),
      installDelay: 600,
      installError: "unavailable",
      results: [
        pluginReport(
          { ...first, status: "up_to_date", installedVersion: "0.3.3" },
          { ...second, status: "updated", installedVersion: "0.3.3" },
        ),
      ],
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  const update = plugins.getByRole("button", { name: "Update plugin" });
  await expect(update).toBeEnabled();
  await plugins
    .getByRole("button", { name: /^Install Thencee plugin for/ })
    .press("Enter");
  await expect(
    plugins.getByRole("button", { name: /^Installing Thencee plugin for/ }),
  ).toBeDisabled();
  await expect(update).toBeDisabled();
  await expect(plugins.getByRole("alert")).toHaveText("Couldn’t install");
  await plugins.getByRole("button", { name: /^Retry install for/ }).click();
  await expect(plugins).toContainText("0.3.3 · Installed");
  await expect(plugins).toContainText(/Reopen .+ to use the plugin\./);
  await expect(
    plugins.getByRole("button", { name: /^Install Thencee plugin for/ }),
  ).toHaveCount(0);
  await update.click();
  await expect(plugins).toContainText("0.3.3 · Updated");
  await expect(plugins).toContainText("0.3.3 · Installed");
  expect(
    (await settingsCalls(page)).filter(({ command }) =>
      [
        "install_orka_plugin",
        "update_orka_plugins",
        "plugin_authorization",
      ].includes(command),
    ),
  ).toEqual([
    { command: "install_orka_plugin", args: { host: first.host } },
    { command: "install_orka_plugin", args: { host: first.host } },
    { command: "update_orka_plugins", args: {} },
  ]);
});

test("retains a pending plugin install when reopening Connections", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const [host] = outdatedPlugins.hosts;
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport({
        ...host,
        status: "not_installed",
        installedVersion: null,
      }),
      deferInstall: true,
    },
  });
  const connectors = settings.getByRole("button", {
    name: "Connections",
    exact: true,
  });
  const profile = settings.getByRole("button", {
    name: "Profile",
    exact: true,
  });
  const plugins = settings.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  const pluginCalls = async () =>
    (await settingsCalls(page)).filter(({ command }) =>
      ["plugin_update_status", "install_orka_plugin"].includes(command),
    );
  expect(await pluginCalls()).toHaveLength(0);

  await connectors.click();
  await plugins
    .getByRole("button", { name: /^Install Thencee plugin for/ })
    .click();
  const installing = plugins.getByRole("button", {
    name: /^Installing Thencee plugin for/,
  });
  await expect(installing).toBeDisabled();
  await profile.click();
  await expect(plugins).toBeHidden();
  await connectors.click();
  await expect(installing).toBeDisabled();
  await page.keyboard.press("Escape");
  await expect(settings).toBeHidden();
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await connectors.click();
  await expect(installing).toBeDisabled();
  expect(await pluginCalls()).toEqual([
    { command: "plugin_update_status", args: {} },
    { command: "install_orka_plugin", args: { host: host.host } },
  ]);

  await page.evaluate(() =>
    (
      window as typeof window & {
        settingsControls: { finishPluginInstall: () => void };
      }
    ).settingsControls.finishPluginInstall(),
  );
  await expect(plugins).toContainText("0.3.3 · Installed");
  await expect(plugins).toContainText(/Reopen .+ to use the plugin\./);
  await profile.click();
  await connectors.click();
  await expect
    .poll(async () => (await pluginCalls()).map(({ command }) => command))
    .toEqual([
      "plugin_update_status",
      "install_orka_plugin",
      "plugin_update_status",
    ]);
  await expect(plugins).toContainText("0.3.3 · Installed");
  await expect(plugins).toContainText(/Reopen .+ to use the plugin\./);
});

test("can update the local plugin package before installing", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const [first, second] = outdatedPlugins.hosts.map(({ host }) => ({
    host,
    installedVersion: null,
  }));
  const oldHost = { ...second, status: "host_update_required" as const };
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { ...first, status: "package_update_required" },
        oldHost,
      ),
      results: [
        pluginReport({ ...first, status: "unavailable" }, oldHost),
        pluginReport({ ...first, status: "not_installed" }, oldHost),
      ],
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = settings.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  const install = plugins.getByRole("button", {
    name: /^Install Thencee plugin for/,
  });
  const update = plugins.getByRole("button", { name: "Update plugin" });

  await expect(plugins).toContainText(
    "Update the local plugin package to install",
  );
  await expect(plugins).toContainText(
    "Update the command-line tools to install",
  );
  expect(
    await plugins.evaluate(
      ({ scrollWidth, clientWidth }) => scrollWidth <= clientWidth,
    ),
  ).toBe(true);
  await expect(install).toHaveCount(0);
  await update.click();
  await plugins.getByRole("button", { name: "Retry plugin update" }).click();
  await expect(install).toBeEnabled();
  await expect(update).toBeDisabled();
});

test("updates both installed Thencee plugins with one action", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: outdatedPlugins,
      updateDelay: 600,
      results: [
        pluginReport(
          { host: "codex", status: "updated", installedVersion: "0.3.3" },
          { host: "claude", status: "updated", installedVersion: "0.3.3" },
        ),
      ],
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  const update = plugins.getByRole("button", { name: "Update plugin" });
  await expect(page.getByText("Not connected", { exact: true })).toBeVisible();
  await expect(update).toBeEnabled();
  await expect(plugins).toContainText("Bundled version 0.3.3");
  await expect(plugins).toContainText("0.3.0 · Update available");
  await expect(plugins).toContainText("0.3.2 · Update available");
  await capture(page, "plugin-update-available");
  await update.press("Enter");
  await expect(
    plugins.getByRole("button", { name: "Updating…" }),
  ).toBeDisabled();
  await expect(plugins).toContainText(
    "Reopen Codex and Claude Code to use the update.",
  );
  await expect(
    plugins.getByText("0.3.3 · Updated", { exact: true }),
  ).toHaveCount(2);
  await expect(update).toBeDisabled();
  await capture(page, "plugin-update-complete");
  expect(
    (await settingsCalls(page)).filter(({ command }) =>
      ["update_orka_plugins", "plugin_authorization"].includes(command),
    ),
  ).toEqual([{ command: "update_orka_plugins", args: {} }]);
});

test("can retry a partial Thencee plugin update in a compact window", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await page.emulateMedia({ reducedMotion: "reduce" });
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: outdatedPlugins,
      results: [
        pluginReport(
          { host: "codex", status: "updated", installedVersion: "0.3.3" },
          { host: "claude", status: "unavailable", installedVersion: null },
        ),
        pluginReport(
          { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
          { host: "claude", status: "updated", installedVersion: "0.3.3" },
        ),
      ],
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await plugins.getByRole("button", { name: "Update plugin" }).click();
  await expect(plugins).toContainText("Couldn’t update");
  await expect(plugins).toContainText("Reopen Codex to use the update.");
  const retry = plugins.getByRole("button", { name: "Retry plugin update" });
  await expect(retry).toBeInViewport();
  expect(
    await plugins.evaluate(
      (element) => element.scrollWidth <= element.clientWidth,
    ),
  ).toBe(true);
  await plugins.scrollIntoViewIfNeeded();
  await capture(page, "plugin-update-retry");
  expect(
    (
      await new AxeBuilder({ page })
        .include(".connector-plugin-update-header")
        .analyze()
    ).violations,
  ).toEqual([]);
  await retry.click();
  await expect(plugins).toContainText(
    "Reopen Codex and Claude Code to use the update.",
  );
  await expect(
    plugins.getByRole("button", { name: "Update plugin" }),
  ).toBeDisabled();
});

test("rechecks plugin status without changing disabled or unavailable installs", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    pluginUpdates: {
      checkError: true,
      status: pluginReport(
        { host: "codex", status: "disabled", installedVersion: "0.3.0" },
        { host: "claude", status: "unavailable", installedVersion: null },
      ),
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await expect(plugins.getByRole("alert")).toHaveText(
    "Couldn’t check installed plugins.",
  );
  await plugins.getByRole("button", { name: "Retry check" }).click();
  await expect(plugins).toContainText(
    "Enable the plugin in Codex to update it here",
  );
  await expect(plugins).toContainText("Plugin controls unavailable");
  await expect(
    plugins.getByRole("button", { name: /^Install Thencee plugin for/ }),
  ).toHaveCount(0);
  await expect(
    plugins.getByRole("button", { name: "Update plugin" }),
  ).toBeDisabled();
  const calls = await settingsCalls(page);
  expect(
    calls.filter(({ command }) => command === "plugin_update_status"),
  ).toHaveLength(2);
  expect(
    calls.filter(({ command }) => command === "update_orka_plugins"),
  ).toHaveLength(0);
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`updates, removes and reinstalls the OpenCode setup at ${viewport.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.emulateMedia({ reducedMotion: "reduce" });
    const current = {
      installedVersion: "0.3.3",
      status: "up_to_date",
    } as const;
    const settings = await settingsFixture(page, {
      noProjects: true,
      pluginUpdates: {
        status: pluginReport(
          { host: "codex", ...current },
          { host: "claude", ...current },
          {
            host: "opencode",
            status: "update_available",
            installedVersion: "0.3.2",
            removable: true,
          },
        ),
        results: [
          pluginReport(
            { host: "codex", ...current },
            { host: "claude", ...current },
            {
              host: "opencode",
              status: "updated",
              installedVersion: "0.3.3",
              removable: true,
            },
          ),
        ],
        removeDelay: 600,
        removeKept: [
          "~/.config/opencode/skills/orka-operate",
          "~/.config/opencode/skills/orka-share-selected",
        ],
      },
    });
    await settings
      .getByRole("button", { name: "Connections", exact: true })
      .click();
    const plugins = page.getByRole("region", {
      name: "Thencee plugin",
      exact: true,
    });
    const update = plugins.getByRole("button", {
      name: "Update plugin",
    });
    const remove = plugins.getByRole("button", {
      name: "Remove Thencee plugin from OpenCode",
      exact: true,
    });
    await expect(plugins).toContainText("OpenCode0.3.2 · Update available");
    await expect(remove).toBeEnabled();
    await expect(
      plugins.getByRole("button", { name: /^Remove Thencee plugin from/ }),
    ).toHaveCount(1);
    await update.click();
    await expect(plugins).toContainText("Reopen OpenCode to use the update.");
    await expect(plugins).toContainText("OpenCode0.3.3 · Updated");
    await capture(page, "plugin-opencode-updated");

    await remove.press("Enter");
    const removing = plugins.getByRole("button", {
      name: "Removing Thencee plugin from OpenCode",
      exact: true,
    });
    await expect(removing).toBeDisabled();
    await expect(removing).toHaveText("Removing…");
    await expect(update).toBeDisabled();
    const removed =
      "Removed Thencee’s plugin and skills from OpenCode, except ~/.config/opencode/skills/orka-operate and ~/.config/opencode/skills/orka-share-selected, which differ from Thencee’s copies. The orka connector stays in OpenCode’s configuration until you delete it there.";
    await expect(plugins.getByText(removed, { exact: true })).toBeVisible();
    await expectPathsWrapAtSlashes(plugins.getByText(removed, { exact: true }));
    await expect(plugins).toContainText("OpenCodeNot installed");
    await expect(remove).toHaveCount(0);
    expect(
      await plugins.evaluate(
        ({ scrollWidth, clientWidth }) => scrollWidth <= clientWidth,
      ),
    ).toBe(true);
    await plugins.scrollIntoViewIfNeeded();
    await capture(page, "plugin-opencode-removed");
    expect(
      (
        await new AxeBuilder({ page })
          .include('.settings-panel[data-section="connections"]')
          .analyze()
      ).violations,
    ).toEqual([]);

    await plugins
      .getByRole("button", {
        name: "Install Thencee plugin for OpenCode",
        exact: true,
      })
      .click();
    await expect(plugins).toContainText("Reopen OpenCode to use the plugin.");
    await expect(plugins.getByText(removed, { exact: true })).toHaveCount(0);
    await expect(remove).toBeEnabled();
    expect(
      (await settingsCalls(page)).filter(({ command }) =>
        [
          "update_orka_plugins",
          "remove_orka_plugin",
          "install_orka_plugin",
        ].includes(command),
      ),
    ).toEqual([
      { command: "update_orka_plugins", args: {} },
      { command: "remove_orka_plugin", args: { host: "opencode" } },
      { command: "install_orka_plugin", args: { host: "opencode" } },
    ]);
  });
}

async function expectPathsWrapAtSlashes(note: Locator) {
  const parts = await note.evaluate((element) => {
    const line = parseFloat(getComputedStyle(element).lineHeight);
    return [...element.querySelectorAll(".connector-path-part")].map(
      (part) => ({
        text: part.textContent,
        lines: Math.round(part.getBoundingClientRect().height / line),
      }),
    );
  });
  expect(parts.length).toBeGreaterThan(0);
  expect(parts.filter(({ lines }) => lines !== 1)).toEqual([]);
}

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`updates, removes and reinstalls the Pi setup at ${viewport.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.emulateMedia({ reducedMotion: "reduce" });
    const current = {
      installedVersion: "0.3.3",
      status: "up_to_date",
    } as const;
    const opencode = { host: "opencode", ...current, removable: true } as const;
    const settings = await settingsFixture(page, {
      noProjects: true,
      pluginUpdates: {
        status: pluginReport(
          { host: "codex", ...current },
          { host: "claude", ...current },
          opencode,
          {
            host: "pi",
            status: "update_available",
            installedVersion: "0.3.2",
            removable: true,
          },
        ),
        results: [
          pluginReport(
            { host: "codex", ...current },
            { host: "claude", ...current },
            opencode,
            {
              host: "pi",
              status: "updated",
              installedVersion: "0.3.3",
              removable: true,
            },
          ),
        ],
        removeDelay: 600,
        removeKept: [
          "~/.pi/agent/skills/orka-operate",
          "~/.pi/agent/skills/orka-share-selected",
        ],
        removeConnector: true,
      },
    });
    await settings
      .getByRole("button", { name: "Connections", exact: true })
      .click();
    const plugins = page.getByRole("region", {
      name: "Thencee plugin",
      exact: true,
    });
    const update = plugins.getByRole("button", {
      name: "Update plugin",
    });
    const remove = plugins.getByRole("button", {
      name: "Remove Thencee plugin from Pi",
      exact: true,
    });
    const removeOpenCode = plugins.getByRole("button", {
      name: "Remove Thencee plugin from OpenCode",
      exact: true,
    });
    await expect(plugins).toContainText("Pi0.3.2 · Update available");
    await update.click();
    await expect(plugins).toContainText(
      "Restart Pi or run /reload to use the update.",
    );
    await expect(plugins).not.toContainText("Reopen");
    await expect(plugins).toContainText("Pi0.3.3 · Updated");
    await plugins.scrollIntoViewIfNeeded();
    await capture(page, "plugin-pi-updated");

    await remove.press("Enter");
    const removing = plugins.getByRole("button", {
      name: "Removing Thencee plugin from Pi",
      exact: true,
    });
    await expect(removing).toBeDisabled();
    await expect(removing).toHaveText("Removing…");
    // Only the host being removed shows progress.
    await expect(removeOpenCode).toBeDisabled();
    await expect(removeOpenCode).toHaveText("Remove");
    await expect(update).toBeDisabled();
    const removed =
      "Removed Thencee’s extension, skills and connector from Pi, except ~/.pi/agent/skills/orka-operate and ~/.pi/agent/skills/orka-share-selected, which differ from Thencee’s copies.";
    await expect(plugins.getByText(removed, { exact: true })).toBeVisible();
    await expectPathsWrapAtSlashes(plugins.getByText(removed, { exact: true }));
    await expect(plugins).toContainText("PiNot installed");
    await expect(remove).toHaveCount(0);
    await expect(removeOpenCode).toBeEnabled();
    expect(
      await plugins.evaluate(
        ({ scrollWidth, clientWidth }) => scrollWidth <= clientWidth,
      ),
    ).toBe(true);
    await plugins.scrollIntoViewIfNeeded();
    await capture(page, "plugin-pi-removed");
    expect(
      (
        await new AxeBuilder({ page })
          .include('.settings-panel[data-section="connections"]')
          .analyze()
      ).violations,
    ).toEqual([]);

    await plugins
      .getByRole("button", {
        name: "Install Thencee plugin for Pi",
        exact: true,
      })
      .click();
    await expect(plugins).toContainText(
      "Restart Pi or run /reload to use the extension.",
    );
    await expect(plugins.getByText(removed, { exact: true })).toHaveCount(0);
    await expect(remove).toBeEnabled();
    expect(
      (await settingsCalls(page)).filter(({ command }) =>
        [
          "update_orka_plugins",
          "remove_orka_plugin",
          "install_orka_plugin",
        ].includes(command),
      ),
    ).toEqual([
      { command: "update_orka_plugins", args: {} },
      { command: "remove_orka_plugin", args: { host: "pi" } },
      { command: "install_orka_plugin", args: { host: "pi" } },
    ]);
  });
}

test("says when Pi keeps its connector and retries a failed Pi removal", async ({
  page,
}) => {
  const reason =
    "Thencee won’t delete files in ~/.pi/agent/extensions/orka, because it’s a link or a file, not a folder. Move it away, then try again.";
  const kept =
    "The orka connector stays in Pi’s configuration until you remove it there.";
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "opencode", status: "not_found", installedVersion: null },
        {
          host: "pi",
          status: "not_found",
          installedVersion: "0.3.3",
          removable: true,
        },
      ),
      removeError: reason,
      removeMessage: kept,
      afterRemoveError: {
        host: "pi",
        status: "update_available",
        installedVersion: "0.3.3",
        removable: true,
      },
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await expect(plugins).toContainText(
    "PiNot found on this Mac · Thencee plugin files remain",
  );
  await expect(plugins).not.toContainText("0.3.3 · Not found");
  await expect(
    plugins.getByRole("button", { name: "Install Thencee plugin for Pi" }),
  ).toHaveCount(0);
  const remove = plugins.getByRole("button", {
    name: "Remove Thencee plugin from Pi",
    exact: true,
  });
  await page.setViewportSize({ width: 900, height: 640 });
  const status = await plugins
    .getByText("Not found on this Mac · Thencee plugin files remain", {
      exact: true,
    })
    .boundingBox();
  const action = await remove.boundingBox();
  expect(status && action).toBeTruthy();
  expect(action!.x).toBeGreaterThanOrEqual(status!.x + status!.width);
  expect(action!.y).toBeLessThan(status!.y + status!.height);
  await remove.click();
  await expect(plugins.getByRole("alert")).toHaveText(reason);
  await expectPathsWrapAtSlashes(plugins.getByRole("alert"));
  // The row shows the setup that is still there.
  await expect(plugins).toContainText("Pi0.3.3 · Update available");
  await expect(remove).toBeEnabled();
  await remove.click();
  await expect(plugins.getByRole("alert")).toHaveCount(0);
  await expect(
    plugins.getByText(
      `Removed Thencee’s extension and skills from Pi. ${kept}`,
      {
        exact: true,
      },
    ),
  ).toBeVisible();
  await expect(remove).toHaveCount(0);
});

test("names only what Remove took from Pi when the connector was already gone", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        {
          host: "pi",
          status: "up_to_date",
          installedVersion: "0.3.3",
          removable: true,
        },
      ),
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await plugins
    .getByRole("button", { name: "Remove Thencee plugin from Pi", exact: true })
    .click();
  await expect(
    plugins.getByText("Removed Thencee’s extension and skills from Pi.", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(plugins).not.toContainText("connector");
});

test("asks for a newer Pi before installing", async ({ page }) => {
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "pi", status: "host_update_required", installedVersion: null },
      ),
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await expect(plugins).toContainText(
    "PiUpdate the command-line tools to install",
  );
  await expect(
    plugins.getByRole("button", { name: /Orka plugin for Pi$/ }),
  ).toHaveCount(0);
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`updates, removes and reinstalls the Antigravity plugin at ${viewport.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.emulateMedia({ reducedMotion: "reduce" });
    const current = {
      installedVersion: "0.3.3",
      status: "up_to_date",
    } as const;
    const settings = await settingsFixture(page, {
      noProjects: true,
      pluginUpdates: {
        status: pluginReport(
          { host: "codex", ...current },
          { host: "claude", ...current },
          {
            host: "antigravity",
            status: "update_available",
            installedVersion: "0.3.2",
            removable: true,
          },
        ),
        results: [
          pluginReport(
            { host: "codex", ...current },
            { host: "claude", ...current },
            {
              host: "antigravity",
              status: "updated",
              installedVersion: "0.3.3",
              removable: true,
            },
          ),
        ],
        removeDelay: 600,
        removeKept: ["~/.gemini/config/plugins/orka/skills/orka-operate"],
        removeConnector: true,
      },
    });
    await settings
      .getByRole("button", { name: "Connections", exact: true })
      .click();
    const plugins = page.getByRole("region", {
      name: "Thencee plugin",
      exact: true,
    });
    const update = plugins.getByRole("button", {
      name: "Update plugin",
    });
    const remove = plugins.getByRole("button", {
      name: "Remove Thencee plugin from Antigravity",
      exact: true,
    });
    await expect(plugins).toContainText("Antigravity0.3.2 · Update available");
    await update.click();
    await expect(plugins).toContainText(
      "Reopen Antigravity to use the update.",
    );
    await expect(plugins).toContainText("Antigravity0.3.3 · Updated");

    await remove.press("Enter");
    const removing = plugins.getByRole("button", {
      name: "Removing Thencee plugin from Antigravity",
      exact: true,
    });
    await expect(removing).toBeDisabled();
    await expect(removing).toHaveText("Removing…");
    await expect(update).toBeDisabled();
    const removed =
      "Removed Thencee’s plugin, skills and connector from Antigravity, except ~/.gemini/config/plugins/orka/skills/orka-operate, which differs from Thencee’s copy.";
    await expect(plugins.getByText(removed, { exact: true })).toBeVisible();
    await expectPathsWrapAtSlashes(plugins.getByText(removed, { exact: true }));
    await expect(plugins).toContainText("AntigravityNot installed");
    await expect(remove).toHaveCount(0);
    expect(
      await plugins.evaluate(
        ({ scrollWidth, clientWidth }) => scrollWidth <= clientWidth,
      ),
    ).toBe(true);
    await plugins.scrollIntoViewIfNeeded();
    await capture(page, "plugin-antigravity-removed");
    expect(
      (
        await new AxeBuilder({ page })
          .include('.settings-panel[data-section="connections"]')
          .analyze()
      ).violations,
    ).toEqual([]);

    await plugins
      .getByRole("button", {
        name: "Install Thencee plugin for Antigravity",
        exact: true,
      })
      .click();
    await expect(plugins).toContainText(
      "Reopen Antigravity to use the plugin.",
    );
    await expect(plugins.getByText(removed, { exact: true })).toHaveCount(0);
    await expect(remove).toBeEnabled();
    expect(
      (await settingsCalls(page)).filter(({ command }) =>
        [
          "update_orka_plugins",
          "remove_orka_plugin",
          "install_orka_plugin",
        ].includes(command),
      ),
    ).toEqual([
      { command: "update_orka_plugins", args: {} },
      { command: "remove_orka_plugin", args: { host: "antigravity" } },
      { command: "install_orka_plugin", args: { host: "antigravity" } },
    ]);
  });
}

test("says when Antigravity keeps the person’s own orka connector", async ({
  page,
}) => {
  const kept =
    "The orka connector stays in Antigravity’s configuration until you remove it there.";
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        {
          host: "antigravity",
          status: "up_to_date",
          installedVersion: "0.3.3",
          removable: true,
        },
      ),
      removeMessage: kept,
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await plugins
    .getByRole("button", {
      name: "Remove Thencee plugin from Antigravity",
      exact: true,
    })
    .click();
  await expect(
    plugins.getByText(
      `Removed Thencee’s plugin and skills from Antigravity. ${kept}`,
      {
        exact: true,
      },
    ),
  ).toBeVisible();
});

test("explains why the Antigravity plugin couldn’t install", async ({
  page,
}) => {
  const message =
    "Antigravity already has a plugin at ~/.gemini/config/plugins/orka that Thencee didn’t install. Move it away, then try again.";
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        {
          host: "antigravity",
          status: "not_installed",
          installedVersion: null,
        },
      ),
      installError: { message },
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await page.setViewportSize({ width: 900, height: 640 });
  await plugins
    .getByRole("button", {
      name: "Install Thencee plugin for Antigravity",
      exact: true,
    })
    .click();
  await expect(plugins.getByRole("alert")).toHaveText(message);
  await expectPathsWrapAtSlashes(plugins.getByRole("alert"));
  await expect(plugins).toContainText("AntigravityCouldn’t install");
  await plugins
    .getByRole("button", {
      name: "Retry install for Antigravity",
      exact: true,
    })
    .click();
  await expect(plugins.getByRole("alert")).toHaveCount(0);
  await expect(plugins).toContainText("Reopen Antigravity to use the plugin.");
});

test("can retry removing the OpenCode setup after a failure", async ({
  page,
}) => {
  const reason =
    "Couldn’t delete ~/.config/opencode/plugins/orka/index.ts. Check that you can change ~/.config/opencode/plugins/orka, then try again.";
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "not_found", installedVersion: null },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        {
          host: "opencode",
          status: "not_found",
          installedVersion: "0.3.3",
          removable: true,
        },
      ),
      removeError: reason,
      afterRemoveError: {
        host: "opencode",
        status: "update_available",
        installedVersion: "0.3.3",
        removable: true,
      },
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await expect(plugins).toContainText("CodexNot found on this Mac");
  await expect(
    plugins.getByText("Not found on this Mac · Thencee plugin files remain", {
      exact: true,
    }),
  ).toBeVisible();
  await expect(plugins).not.toContainText("0.3.3 · Not found");
  const remove = plugins.getByRole("button", {
    name: "Remove Thencee plugin from OpenCode",
    exact: true,
  });
  await page.setViewportSize({ width: 900, height: 640 });
  const status = await plugins
    .getByText("Not found on this Mac · Thencee plugin files remain", {
      exact: true,
    })
    .boundingBox();
  const action = await remove.boundingBox();
  expect(status && action).toBeTruthy();
  expect(action!.x).toBeGreaterThanOrEqual(status!.x + status!.width);
  expect(action!.y).toBeLessThan(status!.y + status!.height);
  await remove.click();
  await expect(plugins.getByRole("alert")).toHaveText(reason);
  await expect(plugins).toContainText("OpenCode0.3.3 · Update available");
  await expect(remove).toBeEnabled();
  await remove.click();
  await expect(plugins.getByRole("alert")).toHaveCount(0);
  await expect(plugins).toContainText("OpenCodeNot installed");
  await expect(remove).toHaveCount(0);
});

test("explains why the OpenCode setup couldn’t install and what it kept", async ({
  page,
}) => {
  const message =
    "OpenCode already has a plugin at ~/.config/opencode/plugins/orka/index.ts that Thencee didn’t install. Move it away, then try again.";
  const settings = await settingsFixture(page, {
    noProjects: true,
    pluginUpdates: {
      status: pluginReport(
        { host: "codex", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "claude", status: "up_to_date", installedVersion: "0.3.3" },
        { host: "opencode", status: "not_installed", installedVersion: null },
      ),
      installError: { message },
      installKept: ["~/.config/opencode/skills/orka-operate"],
    },
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const plugins = page.getByRole("region", {
    name: "Thencee plugin",
    exact: true,
  });
  await plugins
    .getByRole("button", {
      name: "Install Thencee plugin for OpenCode",
      exact: true,
    })
    .click();
  await expect(plugins.getByRole("alert")).toHaveText(message);
  await expectPathsWrapAtSlashes(plugins.getByRole("alert"));
  await expect(plugins).toContainText("OpenCodeCouldn’t install");
  await plugins
    .getByRole("button", { name: "Retry install for OpenCode", exact: true })
    .click();
  await expect(plugins.getByRole("alert")).toHaveCount(0);
  await expect(plugins).toContainText("Reopen OpenCode to use the plugin.");
  await expect(plugins).toContainText(
    "Kept ~/.config/opencode/skills/orka-operate, which differs from Thencee’s copy.",
  );
  await expect(
    plugins.getByRole("button", {
      name: "Remove Thencee plugin from OpenCode",
      exact: true,
    }),
  ).toBeEnabled();
});

test("connector installation instructions open the maintained guide and recover from browser failure", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, { noProjects: true });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  const setup = panel.getByRole("region", { name: "Connect or reconnect" });
  const instructions = setup.getByRole("button", {
    name: "Installation instructions",
    exact: true,
  });
  await expect(instructions).toHaveCSS("box-shadow", /inset/);
  await expect
    .poll(() =>
      setup.evaluate((card) => {
        const steps = card.querySelector("ol")!.getBoundingClientRect();
        const button = card.querySelector("button")!.getBoundingClientRect();
        return button.top - steps.bottom;
      }),
    )
    .toBeGreaterThanOrEqual(12);
  const url =
    "https://github.com/quaylabshq/orka/blob/main/plugins/orka/README.md#connect";
  await instructions.click();
  expect(
    (await settingsCalls(page)).find((call) => call.command === "open_web_link")
      ?.args,
  ).toEqual({ url });
  await page.evaluate(() => {
    const controls = (window as any).settingsControls;
    const internals = (window as any).__TAURI_INTERNALS__;
    const invoke = internals.invoke;
    controls.browserOpenError = true;
    internals.invoke = async (command: string, args: unknown) => {
      if (command === "open_web_link" && controls.browserOpenError)
        throw new Error("Cannot open your browser");
      return invoke(command, args);
    };
  });
  await instructions.click();
  await expect(panel.getByRole("alert")).toContainText(url);
  await expect(instructions).toBeEnabled();
  await page.evaluate(() => {
    (window as any).settingsControls.browserOpenError = false;
  });
  await instructions.click();
  await expect(panel.getByRole("alert")).toHaveCount(0);
});

test("Connections keeps account details visible during recheck and reports retryable errors", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(
    panel.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  const check = panel.getByRole("button", {
    name: "Check connection",
    exact: true,
  });
  const resting = await check.boundingBox();
  const overlay = await check.evaluate(
    (element) => getComputedStyle(element).boxShadow,
  );
  await check.hover();
  expect(await check.boundingBox()).toEqual(resting);
  await expect
    .poll(() =>
      check.evaluate((element) => getComputedStyle(element).boxShadow),
    )
    .not.toBe(overlay);
  await page.evaluate(() => {
    (window as any).settingsControls.pluginStatusDelay = 1200;
  });
  await panel
    .getByRole("button", { name: "Check connection", exact: true })
    .click();
  await expect(
    panel.getByRole("button", { name: "Checking…", exact: true }),
  ).toBeDisabled();
  await expect(
    panel.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  await expect(
    panel.getByRole("button", { name: "Check connection", exact: true }),
  ).toBeEnabled();
  await page.evaluate(() => {
    (window as any).settingsControls.pluginStatusError =
      "Service unavailable. Try again.";
  });
  await panel
    .getByRole("button", { name: "Check connection", exact: true })
    .click();
  await expect(panel.getByRole("alert")).toContainText("Service unavailable");
  await expect(
    panel.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  await expect(
    panel.getByRole("button", { name: "Check connection", exact: true }),
  ).toBeEnabled();
});

test("manual checks acknowledge an unchanged connection and can repeat", async ({
  page,
}) => {
  const settings = await settingsFixture(page, { pluginStatusDelay: 250 });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(panel.getByRole("status")).toHaveText("Not connected");
  const calls = () =>
    settingsCalls(page).then(
      (values) =>
        values.filter(({ command }) => command === "plugin_connection_status")
          .length,
    );
  const before = await calls();
  for (let check = 1; check <= 2; check++) {
    await panel
      .getByRole("button", { name: "Check connection", exact: true })
      .click();
    await expect(
      panel.getByRole("button", { name: "Checking…", exact: true }),
    ).toBeDisabled();
    await expect(panel.getByRole("status")).toHaveText(
      "Connection checked. Not connected",
    );
    expect(await calls()).toBe(before + check);
  }
});

test("hidden connectors still allow manual checks and refresh when visible again", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await page.evaluate(() => {
    Object.defineProperty(document, "hidden", {
      configurable: true,
      value: true,
    });
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(panel.getByRole("status")).toHaveText("Not connected");
  const before = (await settingsCalls(page)).filter(
    ({ command }) => command === "plugin_connection_status",
  ).length;
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  expect(
    (await settingsCalls(page)).filter(
      ({ command }) => command === "plugin_connection_status",
    ),
  ).toHaveLength(before);
  await panel
    .getByRole("button", { name: "Check connection", exact: true })
    .click();
  await expect(panel.getByRole("status")).toHaveText(
    "Connection checked. Not connected",
  );
  await page.evaluate(() => {
    (window as any).settingsControls.pluginState = "linked";
    Object.defineProperty(document, "hidden", { value: false });
    document.dispatchEvent(new Event("visibilitychange"));
  });
  await expect(panel.getByRole("status")).toContainText("Approved on this Mac");
});

test("a manual check joins a pending background check instead of overlapping it", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(panel.getByRole("status")).toHaveText("Not connected");
  const calls = () =>
    settingsCalls(page).then(
      (values) =>
        values.filter(({ command }) => command === "plugin_connection_status")
          .length,
    );
  const before = await calls();
  await page.evaluate(() => {
    (window as any).settingsControls.pluginStatusDelay = 1000;
    window.dispatchEvent(new Event("focus"));
  });
  await expect.poll(calls).toBe(before + 1);
  await panel
    .getByRole("button", { name: "Check connection", exact: true })
    .click();
  await expect(
    panel.getByRole("button", { name: "Checking…", exact: true }),
  ).toBeDisabled();
  await expect(panel.getByRole("status")).toHaveText(
    "Connection checked. Not connected",
  );
  expect(await calls()).toBe(before + 1);
});

test("checks discard an old service response before loading the new service", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(panel.getByRole("status")).toHaveText("Not connected");
  await page.evaluate(() => {
    (window as any).settingsControls.pluginStatusDelay = 2000;
    window.dispatchEvent(new Event("focus"));
    (window as any).settingsState.config.apiUrl = "https://other.example";
    (window as any).settingsEmit("workspace-changed", null);
  });
  await expect(
    panel.getByText("https://other.example", { exact: true }),
  ).toBeVisible();
  await expect(
    panel.getByText("https://test.orka", { exact: true }),
  ).toHaveCount(0);
  await expect(
    panel.getByRole("button", { name: "Check connection", exact: true }),
  ).toBeEnabled();
});

test("one assistant connection shows its active sessions and revokes them together", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  const settings = await settingsFixture(page, {
    pluginClientName: "Codex",
    pluginSessionCount: 5,
  });
  await page.evaluate(() => {
    (window as any).settingsControls.pluginState = "linked";
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  const connections = panel.getByRole("region", { name: "Connector sessions" });
  await expect(
    connections.getByRole("heading", { name: "Codex", exact: true }),
  ).toHaveCount(1);
  await expect(
    connections.getByText("5 active sessions", { exact: true }),
  ).toBeVisible();
  await expect(
    connections.getByText("Read · Write · Manage · Open sessions"),
  ).toBeVisible();
  await capture(page, "live-scopes");
  await expect(
    connections.getByRole("button", { name: "Revoke access" }),
  ).toHaveCount(1);
  await connections.getByRole("button", { name: "Revoke access" }).click();
  await expect(
    connections.getByText("Reconnect required", { exact: true }),
  ).toBeVisible();
  await expect(
    connections.getByText("5 active sessions", { exact: true }),
  ).toHaveCount(0);
  await expect(
    connections.getByRole("button", { name: "Revoke access" }),
  ).toHaveCount(0);
  await expect(panel.getByRole("status")).toHaveText("Reconnect required");
  expect(
    (await settingsCalls(page)).filter(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "revoke",
    ),
  ).toHaveLength(1);
});

test("an idle assistant approval stays revocable without claiming an active connection", async ({
  page,
}) => {
  const settings = await settingsFixture(page, {
    pluginClientName: "Codex",
    pluginRemembered: true,
  });
  await page.evaluate(() => {
    (window as any).settingsControls.pluginState = "idle";
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  const connections = panel.getByRole("region", { name: "Connector sessions" });
  await expect(panel.getByRole("status")).toHaveText("Not connected");
  await expect(
    connections.getByText("No active sessions", { exact: true }),
  ).toBeVisible();
  await expect(
    connections.getByText("0 active sessions", { exact: true }),
  ).toHaveCount(0);
  await expect(
    connections.getByText("Access saved for next time"),
  ).toBeVisible();
  await expect(connections.getByText("Read · Write · Manage")).toBeVisible();
  await capture(page, "idle");
  await connections.getByRole("button", { name: "Revoke access" }).click();
  await expect(connections).toHaveCount(0);
  await expect(panel.getByRole("status")).toHaveText("Not connected");
});

test("long connector identities scroll inside consent without moving its actions", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await settingsFixture(page, {
    pluginClientName:
      "Fixture Assistant with a long organization and workspace name for account approval",
  });
  await page.evaluate(() => {
    (window as any).settingsProfile.displayName =
      "Morgan Taylor with a long readable account name";
    (window as any).settingsProfile.email =
      "morgan.taylor.with.a.long.account.name@example.com";
  });
  const dialog = await openConnection(page);
  await expect(
    dialog.getByRole("heading", { name: /^Connect Fixture Assistant/ }),
  ).toBeVisible();
  await settled(dialog);
  const footer = await dialog.locator("footer").boundingBox();
  await dialog.locator(".connector-consent-note").scrollIntoViewIfNeeded();
  expect(await dialog.locator("footer").boundingBox()).toEqual(footer);
  expect(
    await dialog.evaluate(
      (element) => element.scrollWidth <= element.clientWidth,
    ),
  ).toBe(true);
  await expect(
    dialog.getByRole("button", { name: "Allow connection", exact: true }),
  ).toBeInViewport({ ratio: 1 });
  expect(
    (await new AxeBuilder({ page }).include(".plugin-authorization").analyze())
      .violations,
  ).toEqual([]);
});

test("connector scopes can narrow consent and approved sessions can be revoked", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
  await settingsFixture(page);
  const dialog = await openConnection(page);
  const advanced = dialog.getByRole("button", { name: "Advanced permissions" });
  await expect(advanced).toHaveAttribute("aria-expanded", "false");
  const footer = await dialog.locator("footer").boundingBox();
  await advanced.focus();
  await page.keyboard.press("Enter");
  const checks = dialog.getByRole("checkbox");
  await expect(checks).toHaveCount(8);
  expect(await dialog.locator("footer").boundingBox()).toEqual(footer);
  const inbox = dialog.getByRole("checkbox", {
    name: /read your only me and team inbox/i,
  });
  await expect(inbox).toBeChecked();
  const feedback = dialog.getByRole("checkbox", {
    name: /report product issues/i,
  });
  await expect(feedback).toBeChecked();
  await capture(page, "consent-advanced");
  await expect(checks.nth(0)).toBeDisabled();
  const permission = dialog.locator(".connector-permission").first();
  const box = await permission.locator("input").boundingBox();
  const label = await permission.locator("span").boundingBox();
  expect(label!.x).toBeGreaterThan(box!.x + box!.width);
  expect(Math.abs(label!.y - box!.y)).toBeLessThan(4);
  await feedback.uncheck();
  expect(await dialog.locator("footer").boundingBox()).toEqual(footer);
  await inbox.uncheck();
  await inbox.check();
  await expect(inbox).toBeChecked();
  await inbox.uncheck();
  await checks.nth(1).uncheck();
  await checks.nth(2).uncheck();
  await dialog
    .getByRole("checkbox", {
      name: "Open selected sessions in Codex or Claude.",
    })
    .uncheck();
  await page.keyboard.press("Escape");
  await expect(checks).toHaveCount(0);
  await expect(advanced).toBeFocused();
  await expect(
    dialog.getByText("Read project context.", { exact: true }),
  ).toBeVisible();

  await page.evaluate(() => {
    (
      window as unknown as { settingsControls: { pluginError: string } }
    ).settingsControls.pluginError = "Connection is busy.";
  });
  const allow = dialog.getByRole("button", { name: "Allow connection" });
  await allow.click();
  await expect(dialog.getByRole("alert")).toContainText("Connection is busy.");
  await page.evaluate(() => {
    (
      window as unknown as { settingsControls: { pluginError: string } }
    ).settingsControls.pluginError = "";
  });
  await dialog.getByRole("button", { name: "Retry connection" }).click();
  await expect(
    dialog.getByText("Read project context.", { exact: true }),
  ).toBeVisible();
  await allow.click();
  const confirmation = page.getByRole("dialog", {
    name: "Connection approved",
  });
  await expect(confirmation).toBeVisible();
  const approved = { requestId: "fixture-request", scopes: ["orka.read"] };
  expect(
    (await settingsCalls(page))
      .filter(
        ({ command, args }) =>
          command === "plugin_authorization" && args.operation === "approve",
      )
      .map(({ args }) => args.input),
  ).toEqual([approved, approved]);
  await confirmation.getByRole("button", { name: "Done", exact: true }).click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(
    panel.getByRole("button", { name: "Revoke access" }),
  ).toBeVisible();
  await capture(page, "sessions");
  await panel.getByRole("button", { name: "Revoke access" }).click();
  await expect(panel.getByRole("status")).toHaveText("Reconnect required");
  expect(
    (await settingsCalls(page)).find(
      ({ command, args }) =>
        command === "plugin_authorization" && args.operation === "revoke",
    )?.args.input,
  ).toEqual({ connectionId: "fixture-connection" });
});

test("legacy plugin links cannot create approval and Connections opens without an account", async ({
  page,
}) => {
  const settings = await settingsFixture(page);
  await page.evaluate(() => {
    (window as any).settingsControls.pluginCallback =
      "orka://mcp/authorize?handoff=old&service=https://other.example";
  });
  await page.waitForTimeout(1300);
  await expect(
    page.getByRole("dialog", { name: "Connect to Thencee", exact: true }),
  ).toHaveCount(0);
  expect(
    (await settingsCalls(page)).filter(
      ({ command }) => command === "plugin_authorization",
    ),
  ).toHaveLength(0);
  await page.evaluate(() => {
    (window as any).settingsControls.pluginCallback = "orka://connectors";
  });
  await expect(
    page.locator('.settings-panel[data-section="connections"]'),
  ).toBeVisible();

  await settings.getByRole("button", { name: "Profile", exact: true }).click();
  await settings.getByRole("button", { name: "Sign out", exact: true }).click();
  await page
    .getByRole("dialog", { name: "Sign out?", exact: true })
    .getByRole("button", { name: "Sign out", exact: true })
    .click();
  await expect(settings).toHaveCount(0);
  await page.evaluate(() => {
    (window as any).settingsControls.pluginCallback = "orka://connectors";
  });
  await expect(
    page.getByRole("dialog", { name: "Connections", exact: true }),
  ).toBeVisible();
});

test("connector skeletons never persist account or service details", async ({
  page,
}) => {
  await page.clock.install();
  await page.addInitScript(() => {
    localStorage.setItem("skullet:shapes", "old private layout");
    const writes: string[] = [];
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key === "skullet:shapes") writes.push(value);
      original.call(this, key, value);
    };
    Object.assign(window, { skeletonWrites: writes });
  });
  const settings = await settingsFixture(page);
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  const panel = page.locator('.settings-panel[data-section="connections"]');
  await expect(
    panel.getByText("morgan@example.com", { exact: true }),
  ).toBeVisible();
  await expect(
    panel.getByText("Bundled version 0.3.3", { exact: true }),
  ).toBeVisible();
  await page.clock.runFor(1000);
  expect(
    await page.evaluate(() => localStorage.getItem("skullet:shapes")),
  ).toBe(null);
  expect(await page.evaluate(() => (window as any).skeletonWrites)).toEqual([]);
});

type ConnectorCheck = "connection" | "plugins";

const finishConnectorCheck = (page: Page, check: ConnectorCheck) =>
  page.evaluate(
    (check) => (window as any).settingsControls.finishPluginCheck(check),
    check,
  );

async function connectorAnchors(panel: Locator) {
  return panel.evaluate(async (element) => {
    await Promise.all(
      element
        .getAnimations({ subtree: true })
        .filter(
          (animation) => animation.effect?.getTiming().iterations !== Infinity,
        )
        .map((animation) => animation.finished.catch(() => {})),
    );
    await new Promise<void>((resolve) =>
      requestAnimationFrame(() => requestAnimationFrame(() => resolve())),
    );
    return ["#connector-updates-title", "#connector-setup-title"].map(
      (selector) => {
        const { x, y, height } = element
          .querySelector(selector)!
          .getBoundingClientRect();
        return { x, y: y + element.scrollTop, height };
      },
    );
  });
}

const missingPlugins = pluginReport(
  { host: "codex", status: "not_installed", installedVersion: null },
  { host: "claude", status: "not_installed", installedVersion: null },
  { host: "opencode", status: "not_installed", installedVersion: null },
);
const connectionFailure = "Service unavailable. Try again.";
const connectorLayouts: {
  name: string;
  options?: Parameters<typeof settingsFixture>[1];
  failed?: ConnectorCheck[];
  status?: string;
}[] = [
  { name: "no connections or installed plugins" },
  {
    name: "an email-only account",
    options: {
      pluginAccount: {
        id: "owner",
        email: "morgan@example.com",
        displayName: null,
      },
    },
  },
  {
    name: "a signed-out account",
    options: { pluginAccount: null },
    status: "Sign in to connect",
  },
  {
    name: "a failed connection check",
    options: { pluginStatusError: connectionFailure },
    failed: ["connection"],
  },
  {
    name: "a failed plugin check",
    options: {
      pluginUpdates: { status: missingPlugins, checkError: true },
    },
    failed: ["plugins"],
  },
  {
    name: "both checks failing",
    options: {
      pluginStatusError: connectionFailure,
      pluginUpdates: { status: missingPlugins, checkError: true },
    },
    failed: ["connection", "plugins"],
  },
  {
    name: "wrapped plugin status messages",
    options: {
      pluginUpdates: {
        status: pluginReport(
          {
            host: "codex",
            status: "app_location_required",
            installedVersion: null,
          },
          {
            host: "claude",
            status: "marketplace_conflict",
            installedVersion: null,
          },
          {
            host: "opencode",
            status: "host_update_required",
            installedVersion: null,
          },
        ),
      },
    },
  },
];

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  for (const first of ["connection", "plugins"] as const) {
    for (const scenario of connectorLayouts) {
      test(`Connectors keeps its layout with ${scenario.name}, ${first} first at ${viewport.width}`, async ({
        page,
      }) => {
        await page.setViewportSize(viewport);
        const settings = await settingsFixture(page, {
          ...scenario.options,
          deferPluginChecks: true,
        });
        await page.evaluate(() => document.fonts.ready.then(() => {}));
        await settings
          .getByRole("button", { name: "Connections", exact: true })
          .click();
        const panel = page.locator(
          '.settings-panel[data-section="connections"]',
        );
        await expect(panel.getByRole("status")).toHaveText(
          "Checking connection…",
        );
        await expect(
          panel.getByText("Checking installed plugins…", { exact: true }),
        ).toHaveAttribute("aria-live", "polite");
        const loading = await connectorAnchors(panel);

        const expectCheckResult = async (
          check: ConnectorCheck,
          failed: boolean,
          retry = false,
        ) => {
          if (check === "connection") {
            await expect(panel.getByRole("status")).toHaveText(
              failed
                ? "Couldn’t check connection"
                : `${retry ? "Connection checked. " : ""}${scenario.status ?? "Not connected"}`,
            );
            if (failed) {
              await expect(
                panel.getByRole("alert").filter({ hasText: connectionFailure }),
              ).toBeVisible();
              await expect(
                panel.getByText("Unavailable", { exact: true }),
              ).toBeVisible();
            }
          } else {
            await expect(
              panel.getByText(
                failed
                  ? "Couldn’t check installed plugins."
                  : "Bundled version 0.3.3",
                { exact: true },
              ),
            ).toBeVisible();
            if (failed || retry)
              await expect(
                panel.getByRole("button", {
                  name: /^Install Thencee plugin for/,
                }),
              ).toHaveCount(failed ? 0 : 3);
          }
        };
        const order: ConnectorCheck[] = [
          first,
          first === "connection" ? "plugins" : "connection",
        ];
        for (const check of order) {
          await finishConnectorCheck(page, check);
          await expectCheckResult(
            check,
            scenario.failed?.includes(check) ?? false,
          );
          expect(await connectorAnchors(panel)).toEqual(loading);
        }

        for (const check of scenario.failed ?? []) {
          await page.evaluate((check) => {
            const controls = (window as any).settingsControls;
            controls.pluginStatusError = "";
            controls.deferPluginCheck(check);
          }, check);
          await panel
            .getByRole("button", {
              name: check === "connection" ? "Check connection" : "Retry check",
              exact: true,
            })
            .click();
          if (check === "plugins")
            await expect(
              panel.getByRole("button", {
                name: /^Install Thencee plugin for/,
              }),
            ).toHaveCount(0);
          expect(await connectorAnchors(panel)).toEqual(loading);
          await finishConnectorCheck(page, check);
          await expectCheckResult(check, false, true);
          expect(await connectorAnchors(panel)).toEqual(loading);
        }
      });
    }
  }

  test(`Install keeps keyboard focus when the connection check finishes at ${viewport.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    const settings = await settingsFixture(page, {
      deferPluginChecks: true,
      pluginUpdates: { status: missingPlugins, deferInstall: true },
    });
    await settings
      .getByRole("button", { name: "Connections", exact: true })
      .click();
    const panel = page.locator('.settings-panel[data-section="connections"]');
    await finishConnectorCheck(page, "plugins");
    const install = panel.getByRole("button", {
      name: "Install Thencee plugin for Codex",
      exact: true,
    });
    await expect(install).toBeEnabled();
    for (let tabs = 0; tabs < 20; tabs++) {
      await page.keyboard.press("Tab");
      if (
        await install.evaluate((element) => document.activeElement === element)
      )
        break;
    }
    await expect(install).toBeFocused();
    await expect(install).toHaveCSS("outline-style", "solid");
    const button = await install.elementHandle();
    await finishConnectorCheck(page, "connection");
    await expect(panel.getByRole("status")).toHaveText("Not connected");
    await connectorAnchors(panel);
    await expect(install).toBeFocused();
    expect(
      await install.evaluate((element, button) => element === button, button),
    ).toBe(true);
    await install.press("Enter");
    const installing = panel.getByRole("button", {
      name: "Installing Thencee plugin for Codex",
      exact: true,
    });
    await expect(installing).toBeDisabled();
    expect(
      await installing.evaluate(
        (element, button) => element === button,
        button,
      ),
    ).toBe(true);
    expect(
      (await settingsCalls(page)).filter(
        ({ command }) => command === "install_orka_plugin",
      ),
    ).toEqual([{ command: "install_orka_plugin", args: { host: "codex" } }]);
    await page.evaluate(() =>
      (window as any).settingsControls.finishPluginInstall(),
    );
    await expect(
      panel.getByText("0.3.3 · Installed", { exact: true }),
    ).toBeVisible();
    await expect(
      panel.getByRole("button", {
        name: "Install Thencee plugin for Claude Code",
        exact: true,
      }),
    ).toBeEnabled();
  });
}

const hostedConnections = [
  {
    id: "connection-1",
    clientName: "Claude Code",
    expiresAt: "2026-12-02T12:00:00Z",
    lastUsedAt: "2026-11-19T12:00:00Z",
    expired: false,
  },
  {
    id: "connection-2",
    clientName: "Codex",
    expiresAt: "2026-10-01T12:00:00Z",
    lastUsedAt: null,
    expired: true,
  },
];
const hostedPlugins = pluginReport(
  {
    host: "codex",
    status: "up_to_date",
    installedVersion: "0.3.3",
    transport: "hosted",
  },
  {
    host: "claude",
    status: "up_to_date",
    installedVersion: "0.3.3",
    transport: "hosted",
  },
  {
    host: "opencode",
    status: "up_to_date",
    installedVersion: "0.3.3",
    transport: "local",
  },
);
const hostedCard = (page: Page) =>
  page.getByRole("region", {
    name: "Hosted connections for morgan@example.com",
    exact: true,
  });
const openConnections = async (
  page: Page,
  options: Parameters<typeof settingsFixture>[1],
) => {
  const settings = await settingsFixture(page, {
    noProjects: true,
    ...options,
  });
  await settings
    .getByRole("button", { name: "Connections", exact: true })
    .click();
  return page.locator('.settings-panel[data-section="connections"]');
};

test.describe("Hosted MCP", () => {
  test.use({ locale: "en-US", timezoneId: "UTC" });

  test("Connections shows how each assistant connects and the account's hosted connections", async ({
    page,
  }) => {
    const panel = await openConnections(page, {
      pluginUpdates: { status: hostedPlugins },
      hostedConnections: {
        connections: hostedConnections,
        projectsWithHostedMcpOff: ["Research"],
      },
    });
    const plugins = panel.getByRole("region", {
      name: "Thencee plugin",
      exact: true,
    });
    for (const mode of [
      "Hosted MCP · Sign in with codex mcp login orka",
      "Hosted MCP · Sign in with /mcp",
      "Local connector · Approve its request here",
    ])
      await expect(
        plugins.locator(".connector-plugin-mode", { hasText: mode }),
      ).toHaveText(mode);
    await expect(
      plugins.locator("code", { hasText: "codex mcp login orka" }),
    ).toHaveCSS("font-family", /IBM Plex Mono/);
    const hosted = hostedCard(page);
    await expect(hosted.getByRole("listitem")).toHaveText([
      "Claude CodeLast used Nov 19, 2026 · Expires Dec 2, 2026",
      "CodexNever used · Expired Oct 1, 2026",
    ]);
    await expect(hosted).toContainText(
      "Hosted MCP is off for a project you own: Research. Assistants can’t use it until you turn it on from Manage.",
    );
    await capture(page, "hosted-connections");
    expect(
      (
        await new AxeBuilder({ page })
          .include('.settings-panel[data-section="connections"]')
          .analyze()
      ).violations,
    ).toEqual([]);

    await hosted.getByRole("button", { name: "Manage" }).click();
    expect(
      (await settingsCalls(page)).filter(
        ({ command, args }) =>
          command === "open_web_link" ||
          (command === "settings_command" &&
            args.action === "hosted-connections"),
      ),
    ).toEqual([
      {
        command: "settings_command",
        args: {
          action: "hosted-connections",
          context: { user: "owner", service: "https://test.orka" },
        },
      },
      {
        command: "open_web_link",
        args: { url: "https://dashboard.test.orka/connections" },
      },
    ]);
    await page.evaluate(() => {
      const internals = (window as any).__TAURI_INTERNALS__;
      const invoke = internals.invoke;
      internals.invoke = async (command: string, args: unknown) => {
        if (command === "open_web_link")
          throw new Error("Cannot open your browser");
        return invoke(command, args);
      };
    });
    await hosted.getByRole("button", { name: "Manage" }).click();
    await expect(hosted.getByRole("alert")).toHaveText(
      "Couldn’t open your browser. Open https://dashboard.test.orka/connections to manage hosted connections.",
    );
  });

  test("a service without Hosted MCP shows the local connector and no hosted connections", async ({
    page,
  }) => {
    const panel = await openConnections(page, {
      pluginUpdates: {
        status: pluginReport(
          {
            host: "codex",
            status: "up_to_date",
            installedVersion: "0.3.3",
            transport: "local",
          },
          {
            host: "claude",
            status: "up_to_date",
            installedVersion: "0.3.3",
            transport: "local",
          },
        ),
      },
    });
    await expect(
      panel.locator(".connector-plugin-mode", {
        hasText: "Local connector · Approve its request here",
      }),
    ).toHaveCount(2);
    await expect(
      panel.getByRole("heading", { name: "Connect or reconnect" }),
    ).toBeVisible();
    await expect(panel.getByText(/^Hosted connections/)).toHaveCount(0);
    expect(
      (await settingsCalls(page)).filter(
        ({ command, args }) =>
          command === "settings_command" &&
          args.action === "hosted-connections",
      ),
    ).toEqual([]);
    await capture(page, "local-connector");
  });

  test("an account without hosted connections says so", async ({ page }) => {
    await openConnections(page, {
      pluginUpdates: { status: hostedPlugins },
      hostedConnections: {},
    });
    const hosted = hostedCard(page);
    await expect(hosted).toContainText("No assistants have signed in yet.");
    await expect(hosted.getByRole("listitem")).toHaveCount(0);
    await expect(hosted.getByRole("button", { name: "Manage" })).toBeVisible();
    await capture(page, "hosted-connections-empty");
  });

  test("hosted connections load in place and a failed check can be retried", async ({
    page,
  }) => {
    await openConnections(page, {
      pluginUpdates: { status: hostedPlugins },
      hostedConnections: {
        connections: hostedConnections,
        error: "503: Hosted MCP is temporarily unavailable",
        defer: true,
      },
    });
    const hosted = hostedCard(page);
    await expect(hosted.locator(".loading-region")).toHaveAttribute(
      "aria-busy",
      "true",
    );
    await expect(
      page
        .getByRole("status")
        .filter({ hasText: "Checking hosted connections…" }),
    ).toHaveCount(1);
    await expect(hosted.getByRole("button", { name: "Manage" })).toHaveCount(0);
    await capture(page, "hosted-connections-loading");
    await page.evaluate(() =>
      (window as any).settingsControls.finishHostedConnections(),
    );
    await expect(hosted.getByRole("alert")).toHaveText(
      "Couldn’t check hosted connections: Hosted MCP is temporarily unavailable. Retry",
    );
    await capture(page, "hosted-connections-error");
    await hosted.getByRole("button", { name: "Retry", exact: true }).click();
    await expect(hosted.getByRole("listitem")).toHaveCount(2);
    await expect(hosted.getByRole("alert")).toHaveCount(0);
  });

  test("an update that moves assistants to Hosted MCP tells people to sign in once", async ({
    page,
  }) => {
    const panel = await openConnections(page, {
      pluginUpdates: {
        status: pluginReport(
          {
            host: "codex",
            status: "update_available",
            installedVersion: "0.3.2",
            transport: "hosted",
          },
          {
            host: "claude",
            status: "update_available",
            installedVersion: "0.3.2",
            transport: "hosted",
          },
        ),
        results: [
          pluginReport(
            {
              host: "codex",
              status: "updated",
              installedVersion: "0.3.3",
              transport: "hosted",
              transportChanged: true,
            },
            {
              host: "claude",
              status: "updated",
              installedVersion: "0.3.3",
              transport: "hosted",
              transportChanged: true,
            },
          ),
        ],
      },
    });
    const plugins = panel.getByRole("region", {
      name: "Thencee plugin",
      exact: true,
    });
    await expect(plugins.locator(".connector-plugin-mode")).toHaveCount(0);
    await plugins.getByRole("button", { name: "Update plugin" }).click();
    await expect(plugins).toContainText(
      "Codex and Claude Code now connect to Thencee directly. Sign in once from each. Choose the projects they can use. Actions that only work on this Mac stay in the Thencee app.",
    );
    await expect(plugins.locator(".connector-plugin-mode")).toHaveText([
      "Hosted MCP · Sign in with codex mcp login orka",
      "Hosted MCP · Sign in with /mcp",
    ]);
    await capture(page, "transport-switched");
  });
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`asks the person to sign out each assistant Orka couldn’t, until they’re done, at ${viewport.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.emulateMedia({ colorScheme: "dark", reducedMotion: "reduce" });
    const panel = await openConnections(page, {
      pluginUpdates: {
        status: {
          ...pluginReport(
            {
              host: "codex",
              status: "up_to_date",
              installedVersion: "0.3.3",
              transport: "hosted",
            },
            {
              host: "claude",
              status: "up_to_date",
              installedVersion: "0.3.3",
              transport: "hosted",
            },
            {
              host: "antigravity",
              status: "up_to_date",
              installedVersion: "0.3.3",
              transport: "hosted",
            },
          ),
          signOuts: ["claude", "antigravity"],
        },
      },
    });
    const plugins = panel.getByRole("region", {
      name: "Thencee plugin",
      exact: true,
    });
    const claude = plugins.locator(".connector-plugin-sign-out", {
      hasText: "Claude Code",
    });
    const antigravity = plugins.locator(".connector-plugin-sign-out", {
      hasText: "Antigravity",
    });
    await expect(claude.getByRole("status")).toHaveText(
      "Couldn’t sign Claude Code out of Thencee. Sign out with claude mcp logout plugin:orka:orka.",
    );
    await expect(
      claude.locator("code", { hasText: "claude mcp logout plugin:orka:orka" }),
    ).toHaveCSS("font-family", /IBM Plex Mono/);
    await expect(antigravity).toHaveText(
      "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.Done",
    );
    await expect(antigravity.getByRole("status")).toHaveText(
      "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.",
    );
    // The notices stay until the person is done, so they don't interrupt.
    await expect(plugins.getByRole("alert")).toHaveCount(0);
    // Each notice keeps its text and its Done button on one row, inside the card.
    for (const notice of [claude, antigravity]) {
      const text = await notice.locator("p").boundingBox();
      const done = await notice.getByRole("button").boundingBox();
      const card = await plugins.boundingBox();
      expect(done!.x).toBeGreaterThan(text!.x + text!.width);
      expect(done!.x + done!.width).toBeLessThanOrEqual(card!.x + card!.width);
    }
    await capture(page, `assistant-sign-outs-${viewport.width}`);
    expect(
      (
        await new AxeBuilder({ page })
          .include('.settings-panel[data-section="connections"]')
          .analyze()
      ).violations,
    ).toEqual([]);

    await antigravity
      .getByRole("button", { name: "Done signing Antigravity out of Thencee" })
      .focus();
    await page.keyboard.press("Enter");
    await expect(antigravity).toHaveCount(0);
    await expect(claude).toBeVisible();
    expect(
      (await settingsCalls(page)).filter(
        ({ command }) => command === "dismiss_assistant_sign_out",
      ),
    ).toEqual([
      {
        command: "dismiss_assistant_sign_out",
        args: { host: "antigravity" },
      },
    ]);

    // A Done that can't be saved keeps the notice, and says so.
    await page.evaluate(() => {
      (window as any).settingsControls.pluginDismissError = true;
    });
    await claude
      .getByRole("button", { name: "Done signing Claude Code out of Thencee" })
      .click();
    // Under the notice it is about.
    const unsaved = plugins.locator(
      ".connector-plugin-sign-out + .connector-card-section",
      { has: page.getByRole("alert") },
    );
    await expect(unsaved).toHaveText(
      "Couldn’t save that Claude Code is signed out. Try again.",
    );
    await expect(claude).toBeVisible();
    const notice = await claude.boundingBox();
    expect((await unsaved.boundingBox())!.y).toBeGreaterThanOrEqual(
      notice!.y + notice!.height,
    );
    await capture(page, `assistant-sign-out-unsaved-${viewport.width}`);
    expect(
      (
        await new AxeBuilder({ page })
          .include('.settings-panel[data-section="connections"]')
          .analyze()
      ).violations,
    ).toEqual([]);

    // Done stays done when Connections opens again.
    await page.getByRole("button", { name: "Profile", exact: true }).click();
    await page
      .getByRole("button", { name: "Connections", exact: true })
      .click();
    await expect(
      panel.getByRole("region", { name: "Thencee plugin", exact: true }),
    ).toContainText("Couldn’t sign Claude Code out of Thencee.");
    await expect(panel.locator(".connector-plugin-sign-out")).toHaveCount(1);
    await expect(
      panel.getByText("Couldn’t save that Claude Code is signed out."),
    ).toHaveCount(0);
  });
}
