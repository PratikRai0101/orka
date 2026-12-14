import { test, expect, type Locator, type Page } from "./support/test.js";
import { settingsFixture } from "./fixtures/settings.js";
import {
  addSkillsButton,
  addSkillsCheckbox,
  addSkillsPopover,
  skillsIndexFixture,
} from "./fixtures/skills-index.js";

// Selects, dialogs and overlays stacked inside one another. Already pinned
// elsewhere and not repeated here: dialog name, Escape and initial focus
// (apps/mac/src/components/ui/modal.test.tsx), dialog focus trap and return
// (state-gate.spec.ts:1268-1300), Settings listboxes on the macOS 12.0 API
// baseline (webkit-baseline.spec.ts:66-118), the invite role placeholder
// (knowledge-roles.spec.ts:1009-1045) and Escape from a project menu back to
// the project list (project-context-menu.spec.ts:14-51).

const button = (scope: Locator | Page, name: string) =>
  scope.getByRole("button", { name, exact: true });
/**
 * An outer layer. A modal layer above it hides it from the accessibility
 * tree, so it is found by role including hidden elements; visibility is
 * still checked on screen.
 */
const outer = (page: Page, role: "dialog" | "region", name: string) =>
  page.getByRole(role, { name, exact: true, includeHidden: true });
const settingsRegion = (page: Page) => outer(page, "region", "Settings");

/**
 * Where `upper` overlaps `lower`, whether `upper` is the layer hit at the
 * centre of the overlap and at its own centre.
 */
async function paintsOver(upper: Locator, lower: Locator) {
  const a = (await upper.boundingBox())!;
  const b = (await lower.boundingBox())!;
  const left = Math.max(a.x, b.x);
  const right = Math.min(a.x + a.width, b.x + b.width);
  const top = Math.max(a.y, b.y);
  const bottom = Math.min(a.y + a.height, b.y + b.height);
  expect(right - left, "the layers overlap horizontally").toBeGreaterThan(0);
  expect(bottom - top, "the layers overlap vertically").toBeGreaterThan(0);
  const points = [
    [(left + right) / 2, (top + bottom) / 2],
    [a.x + a.width / 2, a.y + a.height / 2],
  ];
  return upper.evaluate(
    (node, points) =>
      points.map(([x, y]) => node.contains(document.elementFromPoint(x, y))),
    points,
  );
}

test("a project's context menu inside the project list unwinds menu, list, then Settings with Escape", async ({
  page,
}) => {
  await settingsFixture(page);
  const picker = page.getByRole("combobox", {
    name: "Select project",
    exact: true,
  });
  await picker.click();
  const projects = page.getByRole("listbox", {
    name: "Projects",
    exact: true,
    includeHidden: true,
  });
  await page
    .getByRole("option", { name: "Website", exact: true })
    .click({ button: "right" });
  const menu = page.getByRole("menu", {
    name: "Actions for Website",
    exact: true,
  });
  await expect(menu).toBeVisible();
  expect(await paintsOver(menu, projects)).toEqual([true, true]);
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(projects).toBeVisible();
  await expect(settingsRegion(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(projects).toHaveCount(0);
  await expect(settingsRegion(page)).toBeVisible();
  await expect(picker).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(settingsRegion(page)).toHaveCount(0);
});

test("a row's context menu paints over an active toast, and Escape closes the menu but keeps the toast", async ({
  page,
}) => {
  await skillsIndexFixture(page, { count: 60 });
  await addSkillsButton(page).click();
  const popover = addSkillsPopover(page);
  await addSkillsCheckbox(page, "Code review").check();
  await button(popover, "Add 1 skill").click();
  await expect(popover).toHaveCount(0);
  const toast = page.getByRole("status").filter({ hasText: "Code review" });
  await expect(toast).toBeVisible();
  // An inactive app holds the toast's timer.
  await page.evaluate(() => window.dispatchEvent(new Event("blur")));
  // Right-click the list just left of the toast, clear of its icon, so the menu opens across it.
  const box = (await toast.boundingBox())!;
  await page.mouse.click(box.x - 80, box.y, { button: "right" });
  const menu = page.getByRole("menu", { name: "skill actions", exact: true });
  await expect(menu).toBeVisible();
  expect(await paintsOver(menu, toast)).toEqual([true, true]);
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await expect(toast).toBeVisible();
});
