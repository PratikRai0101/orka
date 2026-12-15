import { test, expect, type Page } from "./support/test.js";
import { skillsIndexFixture } from "./fixtures/skills-index.js";

// Behaviour of context menus and "…" menus that must survive a change of menu primitives.
// Shift+F10 and focus return after Escape are pinned in resource-context-menu.spec.ts, Control-click
// and dismissing a menu by clicking another row in lists-index.spec.ts, submenu ArrowRight in
// item-menu.test.tsx and a nested menu closing before its picker in project-context-menu.spec.ts.

const row = (page: Page, name: string) =>
  page
    .getByRole("row")
    .filter({ has: page.getByRole("button", { name, exact: true }) });
const opener = (page: Page, name: string) =>
  row(page, name).getByRole("button", { name, exact: true });
const rightClick = (page: Page, name: string) =>
  row(page, name).click({ button: "right", position: { x: 40, y: 20 } });
const skillMenu = (page: Page) =>
  page.getByRole("menu", { name: "skill actions", exact: true });
const skillOpened = (page: Page) =>
  page.getByRole("button", { name: "Back to Skills", exact: true });
const sort = (page: Page) => page.getByRole("button", { name: /^Sort/ });

test("right-clicking a row while another row's … menu is open opens the row's context menu", async ({
  page,
}) => {
  await skillsIndexFixture(page);
  await row(page, "code-review")
    .getByRole("button", { name: "Actions for code-review", exact: true })
    .click();
  await expect(
    page.getByRole("menu", { name: "Actions for code-review", exact: true }),
  ).toBeVisible();
  await rightClick(page, "pr-polish");
  await expect(page.getByRole("menu")).toHaveCount(1);
  await expect(skillMenu(page)).toBeVisible();
  await expect(skillOpened(page)).toHaveCount(0);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(opener(page, "pr-polish")).toBeFocused();
});

test("choosing a context menu action returns focus to the row it came from", async ({
  page,
}) => {
  await skillsIndexFixture(page);
  await rightClick(page, "code-review");
  await skillMenu(page)
    .getByRole("menuitem", { name: "Copy link", exact: true })
    .click();
  await expect(page.getByRole("menu")).toHaveCount(0);
  await expect(opener(page, "code-review")).toBeFocused();
});

test("pressing a text field outside an open menu closes the menu as the press starts and keeps focus in the field", async ({
  page,
}) => {
  await skillsIndexFixture(page);
  const search = page.getByRole("searchbox", { name: "Search skills" });
  await sort(page).click();
  await expect(page.getByRole("menu")).toBeVisible();
  await search.hover();
  await page.mouse.down();
  await expect(page.getByRole("menu")).toHaveCount(0);
  await page.mouse.up();
  await expect(search).toBeFocused();
  await page.keyboard.type("re");
  await expect(search).toHaveValue("re");
});
