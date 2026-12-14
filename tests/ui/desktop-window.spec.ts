import { expect, test, type Page } from "./support/test.js";

async function startWindow(
  page: Page,
  decorated: boolean,
  platform?: "windows" | "linux",
) {
  await page.addInitScript(
    ({ decorated, platform }) => {
      const commands: string[] = [];
      const callbacks = new Map<number, (event: unknown) => void>();
      let maximized = false;
      let resizeCallback: number | undefined;

      function resize() {
        if (resizeCallback !== undefined)
          callbacks.get(resizeCallback)?.({
            payload: { width: 1160, height: 800 },
          });
      }

      Object.assign(window, {
        isTauri: true,
        windowCommands: commands,
        __TAURI_INTERNALS__: {
          metadata: { currentWindow: { label: "main" } },
          transformCallback: (callback: (event: unknown) => void) => {
            const id = callbacks.size + 1;
            callbacks.set(id, callback);
            return id;
          },
          invoke: async (
            command: string,
            args?: { event: string; handler: number },
          ) => {
            if (command === "snapshot")
              return platform
                ? {
                    platform,
                    user: "test-user",
                    deviceId: "test-device",
                    config: { apiUrl: "https://test.local", syncMinutes: 15 },
                    projects: [],
                    resources: [],
                    bindings: [],
                    conflicts: [],
                    activity: [],
                    outbox: [],
                    errors: [],
                    devices: [],
                    background: true,
                    sync: { online: true, lastSync: "2026-10-20T12:00:00Z" },
                    daemon: { running: true },
                  }
                : new Promise(() => {});
            if (
              command === "plugin:event|listen" &&
              args?.event === "tauri://resize"
            )
              resizeCallback = args.handler;
            if (!command.startsWith("plugin:window|")) return 1;
            const action = command.split("|")[1];
            commands.push(action);
            if (action === "is_decorated") return decorated;
            if (action === "is_maximized") return maximized;
            if (action === "toggle_maximize") {
              maximized = !maximized;
              resize();
            }
          },
        },
      });
    },
    { decorated, platform },
  );
  await page.setViewportSize({ width: 1160, height: 800 });
  await page.goto("/");
  if (platform)
    await expect(
      page.getByRole("heading", { name: "Your projects" }),
    ).toBeVisible();
  else await expect(page.getByRole("status")).toHaveText("Opening Thencee");
}

test("undecorated windows keep accessible controls during startup", async ({
  page,
}) => {
  await startWindow(page, false);
  const controls = page.getByRole("group", { name: "Window controls" });
  const minimize = controls.getByRole("button", { name: "Minimize window" });
  const maximize = controls.getByRole("button", { name: "Maximize window" });
  const restore = controls.getByRole("button", { name: "Restore window" });
  await minimize.focus();
  await expect(minimize).toBeFocused();
  await minimize.press("Enter");
  await maximize.click();
  await restore.click();
  await expect(maximize).toBeVisible();
  await controls.getByRole("button", { name: "Close window" }).click();
  const commands = await page.evaluate(
    () => (window as Window & { windowCommands?: string[] }).windowCommands,
  );
  expect(commands?.filter((command) => !command.startsWith("is_"))).toEqual([
    "minimize",
    "toggle_maximize",
    "toggle_maximize",
    "close",
  ]);
  expect(await page.locator(".ob-shell").boundingBox()).toMatchObject({
    width: 1160,
  });
  expect(await page.evaluate(() => document.documentElement.scrollHeight)).toBe(
    800,
  );
});

test("the native title bar keeps sole control of decorated windows", async ({
  page,
}) => {
  await startWindow(page, true);
  await expect
    .poll(() =>
      page.evaluate(
        () => (window as Window & { windowCommands?: string[] }).windowCommands,
      ),
    )
    .toContain("is_decorated");
  await expect(
    page.getByRole("group", { name: "Window controls" }),
  ).toHaveCount(0);
});

for (const platform of ["windows", "linux"] as const) {
  test(`${platform} Home places the sync status immediately before the window controls`, async ({
    page,
  }) => {
    await startWindow(page, false, platform);
    const header = page.locator(".workspace-header");
    const status = header.locator(".sync-status");
    const controls = header.getByRole("group", { name: "Window controls" });
    for (const [width, height] of [
      [1160, 800],
      [1440, 900],
    ]) {
      await page.setViewportSize({ width, height });
      await expect(status).toBeVisible();
      await expect(controls).toBeVisible();
      const statusBox = (await status.boundingBox())!;
      const controlsBox = (await controls.boundingBox())!;
      expect(statusBox.x + statusBox.width).toBeLessThan(controlsBox.x);
      expect(statusBox.y + statusBox.height / 2).toBeCloseTo(
        controlsBox.y + controlsBox.height / 2,
      );
      await expect(page.locator(".desktop-window-controls")).toHaveCount(0);
      expect(
        await page.evaluate(() => document.documentElement.scrollWidth),
      ).toBe(width);
    }
  });
}
