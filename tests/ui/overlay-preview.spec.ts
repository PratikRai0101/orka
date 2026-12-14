import { test, expect, type Locator, type Page } from "./support/test.js";
import { listsIndexFixture } from "./fixtures/lists-index.js";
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

/**
 * Records, in the page, how long each preview card took to appear after the last pointer or key
 * input. Timing in the page keeps Playwright's round trips out of the measurement, and comparing
 * hover with keyboard keeps the tests free of any particular delay value.
 */
const timePreviews = (page: Page) =>
  page.addInitScript(() => {
    const log = { input: 0, open: false, latencies: [] as number[] };
    Object.assign(window, { previewLog: log });
    const mark = () => {
      log.input = performance.now();
    };
    for (const type of ["pointermove", "pointerover", "keydown", "keyup"])
      document.addEventListener(type, mark, true);
    new MutationObserver(() => {
      const open = [...document.querySelectorAll('[role="tooltip"]')].some(
        (card) =>
          card.getClientRects().length > 0 &&
          getComputedStyle(card).visibility !== "hidden",
      );
      if (open && !log.open) log.latencies.push(performance.now() - log.input);
      log.open = open;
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
