import { test, expect, type Locator } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";
import {
  failHomeSessionTitle,
  metadataLoadingFixture,
  type MetadataWindow,
} from "./fixtures/metadata-loading.js";
import { expectPreviewOf } from "./fixtures/preview-card.js";

async function expectFadingPlaceholder(placeholder: Locator) {
  await expect(placeholder).toHaveCSS("mask-image", /linear-gradient.*35%/);
  await expect(placeholder).toHaveCSS("filter", "blur(0.75px)");
  await expect(placeholder).toHaveCSS("animation-name", "none");
}

for (const width of [1160, 900]) {
  test(`Home fades pending titles while totals and ready rows remain usable at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await metadataLoadingFixture(page);
    const home = page.locator(".project-home-overview");
    const list = page.getByRole("list", { name: "Recently updated resources" });
    await expect(list.locator(".home-update-title-skeleton")).toHaveCount(6);
    await expect(home.getByRole("status")).toHaveText(
      "Loading recent updates…",
    );
    await expect(
      home.getByRole("button", { name: /^View Skills/ }),
    ).toBeEnabled();
    await expect(list.locator("time")).toHaveCount(6);
    await expect(list).toContainText("Updated by you");
    await expectFadingPlaceholder(list.locator(".loading-fade").first());
    await page.screenshot({
      path: info.outputPath(`home-loading-${width}.png`),
    });
    await page.evaluate(() => {
      const state = (window as unknown as MetadataWindow).metadata;
      state.finishes["skill-1"]();
      state.finishes["session-1"]();
    });
    await expect(list.locator(".home-update-title-skeleton")).toHaveCount(4);
    await expect(
      list.getByRole("button", { name: /^Interface review 1/ }),
    ).toBeVisible();
    await expect(
      list.getByRole("button", { name: /^Session decisions 1/ }),
    ).toBeVisible();
    expect(
      (
        await new AxeBuilder({ page })
          .include(".project-home-overview")
          .analyze()
      ).violations,
    ).toEqual([]);
    expect(
      await home.evaluate(
        (element) => element.scrollWidth <= element.clientWidth,
      ),
    ).toBe(true);
    await list.locator('[data-resource-id="session-2"]').click();
    await expect(
      page.getByRole("button", { name: "Back to Sessions", exact: true }),
    ).toBeEnabled();
    await expect(
      page.getByLabel("Conversation", { exact: true }),
    ).toContainText("Review the actual project context.");
  });

  test(`Skills list known names while descriptions load, and the description peek fades until its own arrives at ${width}px`, async ({
    page,
  }, info) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await metadataLoadingFixture(page);
    await page.getByRole("button", { name: /^Skills/ }).click();
    const table = page.locator(".index-table");
    const row = (id: string) =>
      table.locator("tbody tr", {
        has: page.locator(`[data-resource-id="${id}"]`),
      });
    const name = (id: string) => table.locator(`[data-resource-id="${id}"]`);
    await expect(table.locator(".index-table-open")).toHaveText([
      "Review skill 1",
      "Review skill 2",
      "Review skill 3",
    ]);
    await expect(
      page.getByRole("searchbox", { name: "Search skills" }),
    ).toBeEnabled();
    await expect(
      page.getByRole("button", { name: "Add skills", exact: true }),
    ).toBeEnabled();
    await row("skill-1").hover();
    const peek = await expectPreviewOf(page, name("skill-1"));
    await expectFadingPlaceholder(peek.locator(".loading-fade"));
    await page.screenshot({
      path: info.outputPath(`skills-loading-${width}.png`),
    });
    await table.locator('[data-resource-id="skill-2"]').click();
    await expect(
      page.getByRole("button", { name: "Back to Skills", exact: true }),
    ).toBeEnabled();
    await page
      .getByRole("button", { name: "Back to Skills", exact: true })
      .click();
    await page.evaluate(() =>
      (window as unknown as MetadataWindow).metadata.finishes["skill-1"](),
    );
    await row("skill-1").hover();
    await expectPreviewOf(page, name("skill-1"));
    await expect(peek).toContainText(
      "Review spacing, typography, and interaction states.",
    );
    await page.evaluate(() => {
      const state = (window as unknown as MetadataWindow).metadata;
      state.failIds.push("skill-2");
      state.finishes["skill-2"]();
      state.finishes["skill-3"]();
    });
    expect(
      (await new AxeBuilder({ page }).include(".resource-index").analyze())
        .violations,
    ).toEqual([]);
    await row("skill-2").hover();
    await expectPreviewOf(page, name("skill-2"));
    await expect(peek).toHaveText("No description");
    await expect(table.locator(".loading-fade")).toHaveCount(0);
    await expect(peek.locator(".loading-fade")).toHaveCount(0);
  });
}

test("Home settles failed and missing metadata into usable fallback rows", async ({
  page,
}) => {
  await metadataLoadingFixture(page);
  const home = page.locator(".project-home-overview");
  const list = page.getByRole("list", { name: "Recently updated resources" });
  await expect(list.locator(".home-update-title-skeleton")).toHaveCount(6);
  await page.evaluate(() => {
    const state = (window as unknown as MetadataWindow).metadata;
    state.failIds.push("skill-1", "session-1");
    state.nullTitles.push("session-2");
    state.held = false;
    Object.values(state.finishes).forEach((finish) => finish());
  });
  await expect(list.locator(".home-update-title-skeleton")).toHaveCount(0);
  const titleStatus = home.getByRole("status");
  await expect(titleStatus).toContainText(
    "Some session titles are unavailable.",
  );
  await expect(
    home.getByRole("button", { name: "Retry", exact: true }),
  ).toBeVisible();
  for (const title of [
    "Review skill 1",
    "Project session 1",
    "Project session 2",
    "Review skill 3",
  ])
    await expect(
      list.getByRole("button", { name: new RegExp(`^${title}`) }),
    ).toBeEnabled();
  await expect(
    home.getByRole("button", { name: /^View Skills/ }).locator("strong"),
  ).toHaveText("3");
  await expect(list.locator("time")).toHaveCount(6);
  await list.getByRole("button", { name: /^Project session 2/ }).click();
  await expect(
    page.getByRole("button", { name: "Back to Sessions", exact: true }),
  ).toBeEnabled();
  await expect(page.getByLabel("Conversation", { exact: true })).toContainText(
    "Review the actual project context.",
  );
});

test("Home reuses skill names read more than five minutes earlier", async ({
  page,
}) => {
  await page.clock.install();
  await metadataLoadingFixture(page);
  const skillReads = () =>
    page.evaluate(
      () =>
        (window as unknown as MetadataWindow).metadata.calls.filter(
          ({ command }) => command === "inspect_resource",
        ).length,
    );
  await page.evaluate(() => {
    const state = (window as unknown as MetadataWindow).metadata;
    state.held = false;
    Object.values(state.finishes).forEach((finish) => finish());
  });
  const list = page.getByRole("list", { name: "Recently updated resources" });
  const skill = list.getByRole("button", { name: /^Interface review 1/ });
  await expect(skill).toBeVisible();
  await expect.poll(skillReads).toBe(3);
  await page.getByRole("button", { name: /^Skills/ }).click();
  await expect(list).toHaveCount(0);
  await page.clock.fastForward("06:00");
  await page.getByRole("button", { name: "Home", exact: true }).click();
  await expect(skill).toBeVisible();
  await expect(list.locator(".home-update-title-skeleton")).toHaveCount(0);
  expect(await skillReads()).toBe(3);
});

test("Home announces title errors in the existing status region", async ({
  page,
}) => {
  await metadataLoadingFixture(page);
  const updates = page.getByRole("region", { name: "Recent Updates" });
  const status = updates.getByRole("status");
  await expect(status).toHaveText("Loading recent updates…");
  const liveRegion = await status.elementHandle();

  await failHomeSessionTitle(page);

  await expect(updates.getByRole("button", { name: "Retry" })).toBeVisible();
  expect(
    await status.evaluate(
      (element, previous) => element === previous,
      liveRegion,
    ),
  ).toBe(true);
  await expect(status).toHaveText("Some session titles are unavailable.");
  await expect(status).toHaveAttribute("aria-atomic", "true");
  await expect(status.getByRole("button")).toHaveCount(0);
});

for (const preserveOtherFocus of [false, true]) {
  test(`Home keeps Retry focused through failure and ${preserveOtherFocus ? "preserves moved focus" : "hands off focus"} on recovery`, async ({
    page,
  }) => {
    if (preserveOtherFocus)
      await page.setViewportSize({ width: 900, height: 640 });
    await metadataLoadingFixture(page);
    const updates = page.getByRole("region", { name: "Recent Updates" });
    const heading = updates.getByRole("heading", { name: "Recent Updates" });
    const list = updates.getByRole("list", {
      name: "Recently updated resources",
    });
    const status = updates.getByRole("status");
    const retry = updates.getByRole("button", { name: "Retry", exact: true });
    const fallback = list.getByRole("button", { name: /^Project session 1/ });
    const titleCalls = () =>
      page.evaluate(() =>
        (window as unknown as MetadataWindow).metadata.calls
          .filter(({ command }) => command === "session_display_title")
          .map(({ id }) => id),
      );
    const holdRetry = () =>
      page.evaluate(() => {
        const state = (window as unknown as MetadataWindow).metadata;
        state.held = true;
        delete state.finishes["session-1"];
      });
    const finishRetry = async (succeed: boolean) => {
      await page.waitForFunction(() =>
        Boolean(
          (window as unknown as MetadataWindow).metadata.finishes["session-1"],
        ),
      );
      await page.evaluate((success) => {
        const state = (window as unknown as MetadataWindow).metadata;
        if (success) state.failIds = [];
        state.finishes["session-1"]();
      }, succeed);
    };

    await failHomeSessionTitle(page);
    await expect(fallback).toBeEnabled();
    const callsBeforeRetry = await titleCalls();
    expect(callsBeforeRetry.filter((id) => id === "session-1")).toHaveLength(1);
    await holdRetry();
    await retry.focus();
    await page.keyboard.press("Enter");
    await expect(retry).toBeFocused();
    await expect(retry).toBeDisabled();
    await expect(updates.locator(".home-updates-status")).toContainText(
      "Retrying session titles…",
    );
    await expect(status).toHaveText("Retrying session titles…");
    await expect(fallback).toBeEnabled();
    await page.keyboard.press("Enter");
    await finishRetry(false);
    await expect(retry).toBeFocused();
    await expect(retry).toBeEnabled();
    await expect(status).toHaveText("Some session titles are unavailable.");
    expect(await titleCalls()).toEqual([...callsBeforeRetry, "session-1"]);

    await holdRetry();
    await page.keyboard.press("Enter");
    await expect(retry).toBeDisabled();
    if (preserveOtherFocus) await fallback.focus();
    await finishRetry(true);
    await expect(
      list.getByRole("button", { name: /^Session decisions 1/ }),
    ).toBeVisible();
    await expect(retry).toHaveCount(0);
    await expect(status).toHaveText("Finished checking session titles.");
    await expect(
      preserveOtherFocus
        ? list.getByRole("button", { name: /^Session decisions 1/ })
        : heading,
    ).toBeFocused();
    expect(await titleCalls()).toEqual([
      ...callsBeforeRetry,
      "session-1",
      "session-1",
    ]);
  });
}

test("Home and Skills placeholders stop breathing when reduced motion changes", async ({
  page,
}) => {
  await metadataLoadingFixture(page);
  for (const pageName of ["Home", "Skills"]) {
    if (pageName === "Skills") {
      await page.getByRole("button", { name: /^Skills/ }).click();
      await page.locator(".index-table tbody tr").first().hover();
    }
    const placeholder = page.locator(".loading-fade").first();
    await expectFadingPlaceholder(placeholder);
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await expect(placeholder).toHaveCSS("animation-name", "loading-breathe");
    await page.emulateMedia({ reducedMotion: "reduce" });
    await expectFadingPlaceholder(placeholder);
  }
});

test("Sessions reuses ready and in-flight Home titles and retries failed reads", async ({
  page,
}) => {
  await metadataLoadingFixture(page);
  const titleCalls = () =>
    page.evaluate(() =>
      (window as unknown as MetadataWindow).metadata.calls
        .filter(({ command }) => command === "session_display_title")
        .map(({ id }) => id),
    );
  await page.evaluate(() =>
    (window as unknown as MetadataWindow).metadata.finishes["session-1"](),
  );
  await expect(
    page.getByRole("button", { name: /^Session decisions 1/ }),
  ).toBeVisible();

  const sessions = page.getByRole("button", { name: /^Sessions/ });
  await sessions.click();
  const table = page.getByRole("table");
  await expect(
    table.getByRole("button", { name: "Session decisions 1", exact: true }),
  ).toBeEnabled();
  await expect(
    table.getByRole("button", { name: "Project session 2", exact: true }),
  ).toBeEnabled();
  await expect(table).toHaveAttribute("aria-busy", "true");

  await expect.poll(titleCalls).toContain("session-3");
  expect((await titleCalls()).sort()).toEqual([
    "session-1",
    "session-2",
    "session-3",
  ]);
  await page.evaluate(() => {
    const state = (window as unknown as MetadataWindow).metadata;
    state.failIds.push("session-2");
    state.finishes["session-2"]();
    state.finishes["session-3"]();
    state.held = false;
  });
  await expect(
    page.getByText("Some session titles are unavailable."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(table).toHaveAttribute("aria-busy", "false");
  await expect(table).toContainText("Session decisions 2");
  await expect(
    page.getByText("Some session titles are unavailable."),
  ).toHaveCount(0);

  await page.getByRole("button", { name: /^Home/ }).click();
  await sessions.click();
  await expect(table).toHaveAttribute("aria-busy", "false");
  expect((await titleCalls()).sort()).toEqual([
    "session-1",
    "session-2",
    "session-2",
    "session-3",
  ]);
});
