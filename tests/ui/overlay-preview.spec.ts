import { test, expect, type Locator, type Page } from "./support/test.js";
import { listsIndexFixture } from "./fixtures/lists-index.js";
import {
  metadataLoadingFixture,
  type MetadataWindow,
} from "./fixtures/metadata-loading.js";
import {
  addSkillsButton,
  addSkillsCheckbox as skill,
  addSkillsPopover,
  skillsIndexFixture,
} from "./fixtures/skills-index.js";
import {
  expectPreviewOf,
  listBody,
  previewCard,
  settled,
  tab,
} from "./fixtures/preview-card.js";
import { pauseClockAhead } from "./fixtures/clock.js";

/**
 * Records, in the page, how long each preview card took to appear for a control after the last
 * pointer or key input, whether it opened or moved there from another row. Timing in the page
 * keeps Playwright's round trips out of the measurement, and comparing hover with keyboard keeps
 * the tests free of any particular delay value.
 */
const timePreviews = (page: Page) =>
  page.addInitScript(() => {
    const log = {
      input: 0,
      shown: null as Element | null,
      latencies: [] as number[],
    };
    Object.assign(window, { previewLog: log });
    const mark = () => {
      log.input = performance.now();
    };
    for (const type of ["pointermove", "pointerover", "keydown", "keyup"])
      document.addEventListener(type, mark, true);
    new MutationObserver(() => {
      const card = [...document.querySelectorAll('[role="tooltip"]')].find(
        (card) =>
          card.getClientRects().length > 0 &&
          getComputedStyle(card).visibility !== "hidden",
      );
      const shown = card
        ? document.querySelector(`[aria-describedby="${CSS.escape(card.id)}"]`)
        : null;
      if (shown && shown !== log.shown)
        log.latencies.push(performance.now() - log.input);
      log.shown = shown;
    }).observe(document, { subtree: true, childList: true, attributes: true });
  });

const latency = (page: Page) =>
  page.evaluate(() => {
    const { latencies } = (window as any).previewLog as {
      latencies: number[];
    };
    return latencies.at(-1)!;
  });

/** Opens the card with the pointer and returns how long it took to appear. */
const hoverOpen = async (
  page: Page,
  control: Locator,
  within?: Locator | null,
) => {
  await page.mouse.move(0, 0);
  await expect(previewCard(page)).toHaveCount(0);
  await control.hover();
  await expectPreviewOf(page, control, within);
  return latency(page);
};

/** Long enough for a hover preview to have opened, measured from one that did. */
const outwait = (page: Page, hover: number) => page.waitForTimeout(hover * 2);

const sessions = async (page: Page, count?: number) => {
  await timePreviews(page);
  await listsIndexFixture(page, count ? { sessions: count } : {});
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await expect(page.locator(".index-table tbody th").first()).toBeVisible();
};
const title = (page: Page, name: string) =>
  page.getByRole("table").getByRole("button", { name, exact: true });
const actions = (page: Page, name: string) =>
  page.getByRole("button", { name: `Actions for ${name}`, exact: true });
const first = "Fix packaged launcher identity on reinstall";
const second = "Skills index redesign review";
const third = "Skills index redesign review, second pass";

test.describe("list row preview", () => {
  test("opens after a hover delay and at once when Tab reaches the row", async ({
    page,
    browserName,
  }) => {
    await sessions(page);
    const hover = await hoverOpen(page, title(page, second));
    await page.mouse.move(0, 0);
    await expect(previewCard(page)).toHaveCount(0);
    await actions(page, first).focus();
    await tab(page, browserName);
    await expect(title(page, second)).toBeFocused();
    await expectPreviewOf(page, title(page, second));
    expect(await latency(page)).toBeLessThan(hover / 2);
  });

  test("describes the row's name only while it is open", async ({ page }) => {
    await sessions(page);
    const name = title(page, second);
    await expect(name).not.toHaveAttribute("aria-describedby");
    await hoverOpen(page, name);
    const card = previewCard(page);
    await expect(name).toHaveAccessibleDescription(
      (await card.innerText()).replace(/\s+/g, " ").trim(),
    );
    await page.mouse.move(0, 0);
    await expect(card).toHaveCount(0);
    await expect(name).not.toHaveAttribute("aria-describedby");
  });

  test("closes when the list scrolls", async ({ page, browserName }) => {
    await sessions(page, 60);
    await actions(page, first).focus();
    await tab(page, browserName);
    await expectPreviewOf(page, title(page, second));
    await listBody(page).evaluate((element) => element.scrollBy(0, 120));
    await expect(previewCard(page)).toHaveCount(0);
    await expect(title(page, second)).toBeFocused();
  });

  test("closes on Escape, keeps focus on the row and stays closed", async ({
    page,
    browserName,
  }) => {
    await sessions(page);
    const hover = await hoverOpen(page, title(page, third));
    await page.keyboard.press("Escape");
    await expect(previewCard(page)).toHaveCount(0);
    await outwait(page, hover);
    await expect(previewCard(page)).toHaveCount(0);
    await page.mouse.move(0, 0);
    await actions(page, first).focus();
    await tab(page, browserName);
    await expectPreviewOf(page, title(page, second));
    await page.keyboard.press("Escape");
    await expect(previewCard(page)).toHaveCount(0);
    await expect(title(page, second)).toBeFocused();
  });

  for (const opener of ["actions button", "context menu"] as const)
    test(`no row opens its preview while a row's ${opener} menu is open`, async ({
      page,
    }) => {
      await sessions(page);
      const hover = await hoverOpen(page, title(page, third));
      if (opener === "actions button") await actions(page, first).click();
      else {
        // Open it right of the titles so the menu leaves them uncovered.
        const row = page.getByRole("row").filter({
          has: page.getByRole("button", { name: first, exact: true }),
        });
        const { width, height } = (await row.boundingBox())!;
        await row.click({
          button: "right",
          position: { x: width * 0.7, y: height / 2 },
        });
      }
      const menu = page.getByRole("menu");
      await expect(menu).toBeVisible();
      await expect(previewCard(page)).toHaveCount(0);
      for (const name of [first, second]) {
        await title(page, name).hover();
        await outwait(page, hover);
        await expect(previewCard(page)).toHaveCount(0);
      }
      await expect(menu).toBeVisible();
      await page.keyboard.press("Escape");
      await expect(menu).toHaveCount(0);
      await hoverOpen(page, title(page, second));
    });
});

const addSkills = async (page: Page) => {
  await timePreviews(page);
  await skillsIndexFixture(page);
  await addSkillsButton(page).click();
  const popover = addSkillsPopover(page);
  await expect(popover.getByRole("checkbox").nth(1)).toBeVisible();
  return popover;
};

test.describe("add skills preview", () => {
  test("opens after a hover delay and at once on keyboard focus, beside the popover", async ({
    page,
  }) => {
    const popover = await addSkills(page);
    const hover = await hoverOpen(page, skill(page, "Writing guide"), null);
    const card = previewCard(page);
    await expect(card).toContainText("Write clear product copy");
    await expect(card).toHaveAttribute("data-side", "left");
    await settled(card);
    const [box, bounds] = [
      (await card.boundingBox())!,
      (await popover.boundingBox())!,
    ];
    expect(box.x + box.width).toBeLessThanOrEqual(bounds.x);
    await page.mouse.move(0, 0);
    await expect(card).toHaveCount(0);
    await expect(skill(page, "Writing guide")).not.toHaveAttribute(
      "aria-describedby",
    );
    await skill(page, "Code review").focus();
    await expectPreviewOf(page, skill(page, "Code review"), null);
    await page.keyboard.press("ArrowDown");
    await expect(skill(page, "Writing guide")).toBeFocused();
    await expectPreviewOf(page, skill(page, "Writing guide"), null);
    await expect(card).toContainText("Write clear product copy");
    expect(await latency(page)).toBeLessThan(hover / 2);
  });

  test("scrolling during the hover delay cancels the preview", async ({
    page,
  }) => {
    const popover = await addSkills(page);
    const list = popover.getByRole("list", { name: "Global skills" });
    const control = skill(page, "Writing guide");
    const hover = await hoverOpen(page, control, null);
    await page.mouse.move(0, 0);
    await expect(previewCard(page)).toHaveCount(0);
    await control.evaluate((element) => {
      const row = element.closest(".add-skills-row")!;
      const list = row.closest("ul")!;
      row.addEventListener(
        "pointerenter",
        () => window.setTimeout(() => list.scrollBy(0, 2)),
        { once: true },
      );
    });
    await control.hover();
    await expect
      .poll(() => list.evaluate((element) => element.scrollTop))
      .toBe(2);
    await outwait(page, hover);
    await expect(previewCard(page)).toHaveCount(0);
  });

  test("closes when the pointer leaves, the list scrolls, or Escape closes the popover", async ({
    page,
  }) => {
    const popover = await addSkills(page);
    const list = popover.getByRole("list", { name: "Global skills" });
    await hoverOpen(page, skill(page, "Code review"), null);
    await page.mouse.move(0, 0);
    await expect(previewCard(page)).toHaveCount(0);
    await skill(page, "Code review").focus();
    await expectPreviewOf(page, skill(page, "Code review"), null);
    expect(
      await list.evaluate(
        (element) => element.scrollHeight > element.clientHeight,
      ),
    ).toBe(true);
    const scroll = (top: number) =>
      list.evaluate(
        (element, top) =>
          new Promise((resolve) => {
            element.addEventListener("scroll", resolve, { once: true });
            element.scrollTo(0, top);
          }),
        top,
      );
    await scroll(60);
    await expect(previewCard(page)).toHaveCount(0);
    await scroll(0);
    await skill(page, "Writing guide").focus();
    await expectPreviewOf(page, skill(page, "Writing guide"), null);
    await page.keyboard.press("Escape");
    await expect(previewCard(page)).toHaveCount(0);
    await expect(popover).toHaveCount(0);
  });
});

const openDelay = 250;
const closeDelay = 100;
const ease = "cubic-bezier(0.165, 0.84, 0.44, 1)";

type CardEntry = {
  side?: string;
  motion: string[];
  opacity: string;
  scale: number;
  towardRow: number;
};

/**
 * Records each preview card as it mounts: what animates, for how long and with which easing, its
 * opacity on the first frame, and on that frame its width against its settled width and how far
 * its edge facing the row sits toward that row.
 */
const recordCardEntries = (page: Page) =>
  page.evaluate(() => {
    const entries: CardEntry[] = [];
    Object.assign(window, { cardEntries: entries });
    // Waits up to ten frames for the entry to start, so a card that never animates is recorded too.
    const record = (card: HTMLElement, frames = 0) => {
      const animations = card.getAnimations();
      if (!animations.length && frames < 10) {
        requestAnimationFrame(() => record(card, frames + 1));
        return;
      }
      for (const animation of animations) {
        animation.pause();
        animation.currentTime = 0;
      }
      const start = card.getBoundingClientRect();
      const opacity = getComputedStyle(card).opacity;
      for (const animation of animations) animation.finish();
      const end = card.getBoundingClientRect();
      const side = card.dataset.side;
      const toward = {
        below: end.top - start.top,
        above: start.bottom - end.bottom,
        left: start.right - end.right,
        right: end.left - start.left,
      }[side ?? "below"]!;
      entries.push({
        side,
        motion: animations.map((animation) => {
          const effect = animation.effect as KeyframeEffect;
          const properties = new Set(
            effect.getKeyframes().flatMap((keyframe) => Object.keys(keyframe)),
          );
          return [
            [...properties]
              .filter(
                (key) =>
                  !["offset", "computedOffset", "easing", "composite"].includes(
                    key,
                  ),
              )
              .sort()
              .join(", "),
            `${Number(effect.getComputedTiming().duration)}ms`,
            getComputedStyle(card).animationTimingFunction,
          ].join(" ");
        }),
        opacity,
        scale: Math.round((start.width / end.width) * 100) / 100,
        towardRow: Math.round(toward * 10) / 10,
      });
    };
    new MutationObserver((records) => {
      for (const { addedNodes } of records)
        for (const node of addedNodes)
          if (node instanceof HTMLElement && node.matches('[role="tooltip"]'))
            record(node);
    }).observe(document.body, { childList: true, subtree: true });
  });

const cardEntries = (page: Page) =>
  page.evaluate(
    () => (window as unknown as { cardEntries: CardEntry[] }).cardEntries,
  );

/** The same element as `card`, still the only preview card on the page. */
const expectSameCard = async (page: Page, card: Locator, original: unknown) => {
  await expect(previewCard(page)).toHaveCount(1);
  expect(
    await card.evaluate((element, original) => element === original, original),
  ).toBe(true);
};

test.describe("one preview card per list", () => {
  test("moves between list rows as one card, at once and without entering again", async ({
    page,
    browserName,
  }) => {
    await sessions(page);
    await page.emulateMedia({ reducedMotion: "no-preference" });
    await recordCardEntries(page);
    const hover = await hoverOpen(page, title(page, first));
    const card = previewCard(page);
    const original = await card.elementHandle();
    for (const name of [second, third, first]) {
      await title(page, name).hover();
      await expectPreviewOf(page, title(page, name));
      await expectSameCard(page, card, original);
      expect(await latency(page)).toBeLessThan(hover / 2);
    }
    await actions(page, first).focus();
    await tab(page, browserName);
    await expectPreviewOf(page, title(page, second));
    await expectSameCard(page, card, original);
    expect(await cardEntries(page)).toHaveLength(1);
  });

  test("moves between Add skills rows as one card, at once and without entering again", async ({
    page,
  }) => {
    await addSkills(page);
    await recordCardEntries(page);
    const hover = await hoverOpen(page, skill(page, "Code review"), null);
    const card = previewCard(page);
    const original = await card.elementHandle();
    await skill(page, "Writing guide").hover();
    await expectPreviewOf(page, skill(page, "Writing guide"), null);
    await expectSameCard(page, card, original);
    expect(await latency(page)).toBeLessThan(hover / 2);
    await skill(page, "Writing guide").focus();
    await page.keyboard.press("ArrowUp");
    await expect(skill(page, "Code review")).toBeFocused();
    await expectPreviewOf(page, skill(page, "Code review"), null);
    await expectSameCard(page, card, original);
    expect(await cardEntries(page)).toHaveLength(1);
  });

  test(`opens ${openDelay}ms after the pointer rests on a row, closes ${closeDelay}ms after it leaves, and moves to the next row at once`, async ({
    page,
  }) => {
    await page.clock.install();
    await sessions(page);
    await pauseClockAhead(page);
    await title(page, first).hover();
    await page.clock.runFor(openDelay - 1);
    await expect(previewCard(page)).toHaveCount(0);
    await page.clock.runFor(1);
    await expectPreviewOf(page, title(page, first));
    await title(page, second).hover();
    await expectPreviewOf(page, title(page, second));
    await page.mouse.move(0, 0);
    await page.clock.runFor(closeDelay - 1);
    await expectPreviewOf(page, title(page, second));
    await page.clock.runFor(1);
    await expect(previewCard(page)).toHaveCount(0);
    await title(page, third).hover();
    await page.clock.runFor(openDelay - 1);
    await expect(previewCard(page)).toHaveCount(0);
    await page.clock.runFor(1);
    await expectPreviewOf(page, title(page, third));
  });

  test("enters over 100ms from 98% scale and 2px toward its row", async ({
    page,
  }) => {
    await timePreviews(page);
    await skillsIndexFixture(page);
    await recordCardEntries(page);
    await hoverOpen(
      page,
      page
        .getByRole("table")
        .getByRole("button", { name: "code-review", exact: true }),
    );
    await page.mouse.move(0, 0);
    await expect(previewCard(page)).toHaveCount(0);
    await addSkillsButton(page).click();
    await hoverOpen(page, skill(page, "Writing guide"), null);
    const entry = {
      motion: [`opacity, transform 100ms ${ease}`],
      opacity: "0",
      scale: 0.98,
      towardRow: 2,
    };
    expect(await cardEntries(page)).toEqual([
      { side: "below", ...entry },
      { side: "left", ...entry },
    ]);
  });

  test("with reduced motion the card appears and moves without motion", async ({
    page,
  }) => {
    await sessions(page);
    await recordCardEntries(page);
    await hoverOpen(page, title(page, first));
    await title(page, second).hover();
    const card = await expectPreviewOf(page, title(page, second));
    await expect(card).toHaveCSS("animation-name", "none");
    expect(await card.evaluate((element) => element.getAnimations())).toEqual(
      [],
    );
    expect(await cardEntries(page)).toEqual([
      { side: "below", motion: [], opacity: "1", scale: 1, towardRow: 0 },
    ]);
  });

  test("moved to a row whose description is still loading, shows that row's placeholder, not the last row's description", async ({
    page,
  }) => {
    await metadataLoadingFixture(page);
    await page.getByRole("button", { name: /^Skills/ }).click();
    const loading = title(page, "Review skill 2");
    await expect(loading).toBeVisible();
    await expect
      .poll(() =>
        page.evaluate(
          () =>
            typeof (window as unknown as MetadataWindow).metadata.finishes[
              "skill-1"
            ],
        ),
      )
      .toBe("function");
    await page.evaluate(() =>
      (window as unknown as MetadataWindow).metadata.finishes["skill-1"](),
    );
    const loaded = title(page, "Interface review 1");
    await loaded.hover();
    const card = await expectPreviewOf(page, loaded);
    await expect(card).toContainText(
      "Review spacing, typography, and interaction states.",
    );
    await loading.hover();
    await expectPreviewOf(page, loading);
    await expect(card.locator(".loading-fade")).toHaveCount(1);
    await expect(card).not.toContainText("Review spacing");
  });
});
