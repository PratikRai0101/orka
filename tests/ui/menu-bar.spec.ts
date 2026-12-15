import { test, expect } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import type { MenuBarSnapshot } from "../../apps/mac/src/components/menu-bar/menu-bar.js";

declare global {
  interface Window {
    menuBarFixture: {
      state: MenuBarSnapshot;
      calls: { name: string; args?: Record<string, unknown> }[];
      failure: string;
      holdSnapshot: boolean;
      releaseSnapshot?: () => void;
    };
  }
}

test.beforeEach(async ({ page }) => {
  await page.setViewportSize({ width: 360, height: 352 });
  await page.addInitScript(() => {
    const fixture: Window["menuBarFixture"] = {
      state: {
        user: "synthetic-user",
        onboarding: false,
        running: true,
        sync: { online: true, lastSync: new Date().toISOString() },
        progress: null,
        projectCount: 2,
        pending: 0,
        issues: 0,
      },
      calls: [],
      failure: "",
      holdSnapshot: false,
    };
    Object.assign(window, {
      menuBarFixture: fixture,
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        unregisterCallback: () => {},
        invoke: async (name: string, args?: Record<string, unknown>) => {
          fixture.calls.push({ name, args });
          if (name === "menu_bar_snapshot") {
            const snapshot = structuredClone(fixture.state);
            if (fixture.holdSnapshot) {
              fixture.holdSnapshot = false;
              snapshot.progress = { label: "Stale poll result" };
              await new Promise<void>((resolve) => {
                fixture.releaseSnapshot = resolve;
              });
            }
            return snapshot;
          }
          if (
            name === "menu_bar_action" &&
            args?.action === "sync" &&
            fixture.failure
          )
            throw fixture.failure;
          if (name === "menu_bar_action" && args?.action === "sync")
            fixture.state.progress = { label: "Checking local files" };
          return null;
        },
      },
    });
  });
  await page.goto("/?menu-bar=1");
  await expect(
    page.getByRole("button", { name: "Sync now", exact: true }),
  ).toBeEnabled();
});

test("sync button owns the only moving icon and shows live phase counts below", async ({
  page,
}) => {
  await page.getByRole("button", { name: "Sync now", exact: true }).click();
  const sync = page.getByRole("button", { name: "Syncing…" });
  await expect(sync).toBeDisabled();
  await expect(sync.locator(".menu-bar-spinning")).toHaveCount(1);
  await expect(page.getByRole("status")).toHaveText("Checking local files");
  await expect(page.getByRole("progressbar")).toHaveCount(0);
  await page.evaluate(() => {
    window.menuBarFixture.state.progress = {
      label: "Uploading changes",
      completed: 2,
      total: 8,
      detail: "Orka · AGENTS.md",
    };
  });
  await expect(page.getByRole("progressbar")).toHaveAttribute("value", "2");
  await expect(page.getByRole("progressbar")).toHaveAttribute("max", "8");
  await expect(page.getByText("2 of 8")).toBeVisible();
  await expect(page.getByText("Orka · AGENTS.md")).toBeVisible();
  await page.evaluate(() => {
    window.menuBarFixture.state.progress = null;
  });
  await expect(
    page.getByRole("button", { name: "Sync now", exact: true }),
  ).toBeEnabled();
  expect(
    await page.evaluate(
      () =>
        window.menuBarFixture.calls.filter(
          (call) =>
            call.name === "menu_bar_action" && call.args?.action === "sync",
        ).length,
    ),
  ).toBe(1);
});

test("opening, quitting and Escape use native lifecycle actions", async ({
  page,
}) => {
  await page.getByRole("button", { name: "Open Thencee", exact: true }).click();
  await page.getByRole("button", { name: "Quit Thencee", exact: true }).click();
  await page.keyboard.press("Escape");
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.menuBarFixture.calls
          .filter((call) => call.name === "menu_bar_action")
          .map((call) => call.args?.action),
      ),
    )
    .toEqual(["open", "quit", "close"]);
  expect(
    await page.evaluate(() =>
      window.menuBarFixture.calls.some((call) =>
        ["snapshot", "background_agent"].includes(call.name),
      ),
    ),
  ).toBe(false);
});

test("a late poll keeps the newer sync status", async ({ page }) => {
  await page.evaluate(() => {
    window.menuBarFixture.holdSnapshot = true;
  });
  await page.waitForFunction(() => !!window.menuBarFixture.releaseSnapshot);
  await page.getByRole("button", { name: "Sync now", exact: true }).click();
  const status = page.getByRole("status");
  await expect(status).toHaveText("Checking local files");
  const pollCount = await status.evaluate((element) => {
    const observer = new MutationObserver(() => {
      if (element.textContent === "Stale poll result") {
        element.setAttribute("data-stale-poll", "");
        observer.disconnect();
      }
    });
    observer.observe(element, {
      childList: true,
      characterData: true,
      subtree: true,
    });
    const count = window.menuBarFixture.calls.filter(
      ({ name }) => name === "menu_bar_snapshot",
    ).length;
    window.menuBarFixture.releaseSnapshot?.();
    return count;
  });
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.menuBarFixture.calls.filter(
            ({ name }) => name === "menu_bar_snapshot",
          ).length,
      ),
    )
    .toBeGreaterThan(pollCount);
  await expect(status).not.toHaveAttribute("data-stale-poll");
  await expect(status).toHaveText("Checking local files");
});

test("the system tray uses an opaque sync overview and the shared actions", async ({
  page,
}) => {
  await page.emulateMedia({ colorScheme: "dark" });
  await page.goto("/?menu-bar=1&system-tray=windows");
  await page.evaluate(() => {
    const { state } = window.menuBarFixture;
    state.sync = { online: false, error: "Network unavailable" };
    state.pending = 8;
    state.issues = 3;
  });

  const panel = page.getByRole("main", { name: "Thencee system tray" });
  await expect(panel).toHaveCSS("background-color", "rgb(18, 18, 18)");
  await expect(panel).toHaveCSS("border-left-width", "0px");
  await expect(panel).toHaveCSS("border-bottom-left-radius", "0px");
  await expect(panel.getByRole("status")).toHaveText(
    "Offline. Changes stay on this device.",
  );
  await expect(panel.getByRole("definition")).toHaveText(["2", "8", "3"]);

  await panel.getByRole("button", { name: "Sync now" }).click();
  await expect(panel.getByRole("status")).toHaveText("Checking local files");
  await panel.getByRole("button", { name: "Open Thencee" }).click();
  await panel.getByRole("button", { name: "Quit Thencee" }).click();
  await page.keyboard.press("Escape");
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.menuBarFixture.calls
          .filter((call) => call.name === "menu_bar_action")
          .map((call) => call.args?.action),
      ),
    )
    .toEqual(["sync", "open", "quit", "close"]);
});

test("the sync panel selects the Thencee lockup for the current appearance", async ({
  page,
}) => {
  const logo = page.getByRole("img", { name: "Thencee" });
  for (const [colorScheme, variant] of [
    ["light", "ink"],
    ["dark", "cream"],
  ] as const) {
    await page.emulateMedia({ colorScheme });
    await expect(logo).toBeVisible();
    await expect
      .poll(() =>
        logo.evaluate((image: HTMLImageElement) =>
          image.complete && image.naturalWidth > 0 ? image.currentSrc : "",
        ),
      )
      .toMatch(`/brand/thencee-lockup-${variant}@2x.png`);
  }
});

test("failed sync requests show an error and allow retry", async ({ page }) => {
  await page.evaluate(() => {
    window.menuBarFixture.failure = "Unable to request sync. Try again.";
  });
  const sync = page.getByRole("button", { name: "Sync now", exact: true });
  await sync.click();
  await expect(page.getByRole("alert")).toContainText("Unable to request sync");
  await expect(sync).toBeEnabled();
  await page.evaluate(() => {
    window.menuBarFixture.failure = "";
  });
  await sync.click();
  await expect(page.getByRole("button", { name: "Syncing…" })).toBeDisabled();
});

test("offline, stopped, signed out and setup states report actual availability", async ({
  page,
}) => {
  await page.evaluate(() => {
    window.menuBarFixture.state.sync = {
      online: false,
      error: "Network unavailable",
    };
  });
  await expect(page.getByRole("status")).toContainText("Offline");
  await expect(
    page.getByRole("button", { name: "Sync now", exact: true }),
  ).toBeEnabled();
  await page.evaluate(() => {
    window.menuBarFixture.state.running = false;
  });
  await expect(page.getByRole("status")).toContainText("Sync stopped");
  await expect(
    page.getByRole("button", { name: "Sync now", exact: true }),
  ).toBeDisabled();
  await page.evaluate(() => {
    window.menuBarFixture.state.user = null;
  });
  await expect(page.getByRole("status")).toContainText("sign in");
  await expect(
    page.getByRole("button", { name: "Sync now", exact: true }),
  ).toHaveCount(0);
  await expect(page.locator(".menu-bar-counts")).toHaveCount(0);
  const open = page.getByRole("button", { name: "Open Thencee", exact: true });
  const quit = page.getByRole("button", { name: "Quit Thencee", exact: true });
  await expect(open).toHaveCount(1);
  await expect(open).toBeEnabled();
  await expect(quit).toBeEnabled();
  await page.evaluate(() => {
    window.menuBarFixture.state.onboarding = true;
  });
  await expect(page.getByRole("status")).toContainText("finish setup");
  await expect(open).toHaveCount(1);
  await open.click();
  await expect
    .poll(() =>
      page.evaluate(() =>
        window.menuBarFixture.calls
          .filter((call) => call.name === "menu_bar_action")
          .map((call) => call.args?.action),
      ),
    )
    .toEqual(["open"]);
});

test("compact list stays within its window and supports keyboard and reduced motion", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.keyboard.press("Tab");
  await expect(
    page.getByRole("button", { name: "Sync now", exact: true }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(page.getByRole("button", { name: "Syncing…" })).toBeDisabled();
  const bounds = await page.evaluate(() => ({
    width: document.documentElement.scrollWidth,
    height: document.documentElement.scrollHeight,
    footer: document.querySelector(".menu-bar-footer")!.getBoundingClientRect()
      .bottom,
    animation: getComputedStyle(document.querySelector(".menu-bar-spinning")!)
      .animationName,
  }));
  expect(bounds.width).toBe(360);
  expect(bounds.height).toBe(352);
  expect(bounds.footer).toBeLessThanOrEqual(352);
  expect(bounds.animation).toBe("none");
  await expect(page.getByRole("term")).toHaveText([
    "Projects",
    "Queued changes",
    "Sync issues",
  ]);
  await expect(page.getByRole("definition")).toHaveText(["2", "0", "0"]);
  await expect(
    page.getByText("Connected projects", { exact: true }),
  ).toHaveCount(0);
  await expect(page.getByText("Keep syncing after you quit")).toHaveCount(0);
  await expect(page.getByText("Your workspace, in sync")).toHaveCount(0);
  const accessibility = await new AxeBuilder({ page }).analyze();
  expect(accessibility.violations).toEqual([]);
});

test("idle spacing is compact and native height follows animated progress", async ({
  page,
}) => {
  const panel = page.locator(".menu-bar-panel");
  const idle = await panel.boundingBox();
  expect(idle!.height).toBeLessThan(300);
  const spacing = await page.evaluate(() => {
    const status = document
      .querySelector(".menu-bar-progress")!
      .getBoundingClientRect();
    const counts = document
      .querySelector(".menu-bar-counts")!
      .getBoundingClientRect();
    const row = document
      .querySelector(".menu-bar-counts > div:last-child")!
      .getBoundingClientRect();
    const footer = document
      .querySelector(".menu-bar-footer")!
      .getBoundingClientRect();
    return {
      afterStatus: counts.top - status.bottom,
      afterIssues: footer.top - row.bottom,
    };
  });
  expect(spacing.afterStatus).toBeLessThanOrEqual(16);
  expect(spacing.afterIssues).toBeLessThanOrEqual(12);
  await page.evaluate(() => {
    window.menuBarFixture.calls = [];
    window.menuBarFixture.state.progress = {
      label: "Uploading changes",
      detail: "Orka · AGENTS.md",
      completed: 1,
      total: 3,
    };
  });
  await expect
    .poll(async () => Math.round((await panel.boundingBox())!.height))
    .toBe(Math.round(idle!.height + 30));
  const heights = await page.evaluate(() =>
    window.menuBarFixture.calls
      .filter((call) => call.name === "menu_bar_resize")
      .map((call) => Number(call.args?.height)),
  );
  expect(
    heights.some(
      (height) => height > idle!.height && height < idle!.height + 30,
    ),
  ).toBe(true);
  await expect
    .poll(() =>
      page.evaluate(
        () =>
          window.menuBarFixture.calls
            .filter((call) => call.name === "menu_bar_resize")
            .at(-1)?.args?.height,
      ),
    )
    .toBe(Math.ceil(idle!.height + 30));
  await page.evaluate(() => {
    window.menuBarFixture.state.progress = {
      label: "Uploading changes",
      completed: 2,
      total: 3,
    };
  });
  await expect
    .poll(async () => Math.round((await panel.boundingBox())!.height))
    .toBe(Math.round(idle!.height + 12));
  const bar = await page.getByRole("progressbar").boundingBox();
  const extra = await page.locator(".menu-bar-progress-extra").boundingBox();
  expect(bar!.y).toBeGreaterThanOrEqual(extra!.y);
  expect(bar!.y + bar!.height).toBeLessThanOrEqual(
    extra!.y + extra!.height + 0.5,
  );
  await page.evaluate(() => {
    window.menuBarFixture.state.progress = null;
  });
  await expect
    .poll(async () => Math.round((await panel.boundingBox())!.height))
    .toBe(Math.round(idle!.height));
});

test("menu bar overview visual evidence", async ({ page }) => {
  await page.evaluate(() => {
    window.menuBarFixture.state.pending = 3;
  });
  await expect(page.getByRole("definition")).toHaveText(["2", "3", "0"]);
  await page
    .locator(".menu-bar-panel")
    .screenshot({ path: "artifacts/menu-bar-overview.png" });
  await page.evaluate(() => {
    window.menuBarFixture.state.progress = {
      label: "Uploading changes",
      completed: 2,
      total: 8,
      detail: "Orka · AGENTS.md",
    };
  });
  await expect(page.getByRole("progressbar")).toBeVisible();
  await expect
    .poll(async () =>
      Math.round(
        (await page.locator(".menu-bar-progress-extra").boundingBox())!.height,
      ),
    )
    .toBe(30);
  await page
    .locator(".menu-bar-panel")
    .screenshot({ path: "artifacts/menu-bar-syncing.png" });
});
