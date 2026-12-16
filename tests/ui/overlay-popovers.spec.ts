import { test, expect, type Locator, type Page } from "./support/test.js";
import { skillFixture, detail } from "./fixtures/skill-detail.js";
import { settingsFixture } from "./fixtures/settings.js";

// Popover behaviour that must survive a change of primitives: how each opens, where focus lands,
// where it goes back to, and what dismisses it. Elements are found by role and name only.
// Already pinned elsewhere: the project switcher's keys (workspace-shell.spec.ts).

const keyboardOpeners = ["Enter", "Space"] as const;

/** Nothing inside the app holds focus: the closed popover did not hand it back to its trigger. */
const expectFocusOnPage = (page: Page) =>
  expect
    .poll(() => page.evaluate(() => document.activeElement === document.body))
    .toBe(true);

async function expectEscapeReturnsFocus(
  page: Page,
  popover: Locator,
  trigger: Locator,
) {
  await page.keyboard.press("Escape");
  await expect(popover).toHaveCount(0);
  await expect(trigger).toBeFocused();
}

test("an action popover opens on its first item and returns focus only after Escape", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await skillFixture(page);
  const view = detail(page);
  const trigger = view.getByRole("button", { name: "Files, 4", exact: true });
  const popover = page.getByRole("dialog", { name: "Files", exact: true });
  const first = popover.getByRole("button", { name: /SKILL\.md/ });
  await trigger.click();
  await expect(first).toBeFocused();
  await expectEscapeReturnsFocus(page, popover, trigger);
  for (const key of keyboardOpeners) {
    await trigger.press(key);
    await expect(first).toBeFocused();
    await expectEscapeReturnsFocus(page, popover, trigger);
  }
  await trigger.click();
  await view
    .getByRole("heading", { name: "issue-investigate-followup", exact: true })
    .click();
  await expect(popover).toHaveCount(0);
  await expectFocusOnPage(page);
});

const projectPicker = (page: Page) =>
  page.getByRole("combobox", { name: "Select project", exact: true });
const projectOption = (page: Page, name: string) =>
  page.getByRole("option", { name, exact: true });

test("the sidebar project picker truncates long names without clipping its icon or chevron", async ({
  page,
}) => {
  await page.setViewportSize({ width: 900, height: 640 });
  await settingsFixture(page, { openSettings: false, long: true });
  const trigger = projectPicker(page);
  const name = "Orka project with a long readable name";
  const label = trigger.getByText(name, { exact: true });

  await expect(trigger).toHaveAttribute("title", name);
  await expect(trigger).toHaveAccessibleDescription(`${name} owner`, {
    ignoreCase: true,
  });
  await expect(trigger.getByText("owner", { exact: true })).toBeVisible();
  await expect(label).toHaveCSS("text-overflow", "ellipsis");
  expect(
    await label.evaluate(
      (element) => element.scrollWidth > element.clientWidth,
    ),
  ).toBe(true);

  const button = (await trigger.boundingBox())!;
  for (const selector of [
    ".project-selector-symbol",
    ".project-selector-chevron",
  ]) {
    const bounds = (await trigger.locator(selector).boundingBox())!;
    expect(bounds.x).toBeGreaterThanOrEqual(button.x);
    expect(bounds.x + bounds.width).toBeLessThanOrEqual(
      button.x + button.width,
    );
  }
});

test("the project switcher focuses the chosen project on open and returns focus after a pointer choice", async ({
  page,
}) => {
  await settingsFixture(page, { openSettings: false });
  const trigger = projectPicker(page);
  const list = page.getByRole("listbox", { name: "Projects", exact: true });
  await trigger.click();
  await expect(projectOption(page, "Orka")).toBeFocused();
  await projectOption(page, "Website").click();
  await expect(list).toHaveCount(0);
  await expect(trigger).toContainText("Website");
  await expect(trigger).toBeFocused();
  for (const key of keyboardOpeners) {
    await trigger.press(key);
    await expect(projectOption(page, "Website")).toBeFocused();
    await expectEscapeReturnsFocus(page, list, trigger);
  }
  await trigger.press("ArrowUp");
  await expect(projectOption(page, "Website")).toBeFocused();
  await expectEscapeReturnsFocus(page, list, trigger);
  await trigger.click();
  await page.getByRole("heading", { level: 1 }).click();
  await expect(list).toHaveCount(0);
  await expectFocusOnPage(page);
});

test("the project switcher closes before an option's menu action runs and then hands focus on", async ({
  page,
}) => {
  await settingsFixture(page, { openSettings: false, websiteRole: "owner" });
  const trigger = projectPicker(page);
  const list = page.getByRole("listbox", { name: "Projects", exact: true });
  const actions = page.getByRole("menu", {
    name: "Actions for Website",
    exact: true,
  });
  // An action that leaves focus alone returns it to the switcher's trigger.
  await trigger.click();
  await projectOption(page, "Website").press("Shift+F10");
  await actions
    .getByRole("menuitem", { name: "Open project", exact: true })
    .press("Enter");
  await expect(list).toHaveCount(0);
  await expect(trigger).toContainText("Website");
  await expect(trigger).toBeFocused();

  // An action that opens a dialog runs once the list has gone, and the dialog keeps focus.
  await trigger.click();
  await projectOption(page, "Orka").click({ button: "right" });
  await page.evaluate(() => {
    const order: string[] = [];
    (window as unknown as { order: string[] }).order = order;
    new MutationObserver(() => {
      for (const [step, present] of [
        ["list closed", !document.querySelector('[role="listbox"]')],
        [
          "dialog opened",
          Array.from(document.querySelectorAll('[role="dialog"]')).some(
            (dialog) => !dialog.querySelector('[role="listbox"]'),
          ),
        ],
      ] as const)
        if (present && !order.includes(step)) order.push(step);
    }).observe(document.body, { childList: true, subtree: true });
  });
  await page
    .getByRole("menu", { name: "Actions for Orka", exact: true })
    .getByRole("menuitem", { name: "Delete project…", exact: true })
    .click();
  const dialog = page.getByRole("dialog", { name: "Delete project?" });
  await expect(
    dialog.getByRole("textbox", { name: "Project name", exact: true }),
  ).toBeFocused();
  await expect(list).toHaveCount(0);
  expect(
    await page.evaluate(() => (window as unknown as { order: string[] }).order),
  ).toEqual(["list closed", "dialog opened"]);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(trigger).toBeFocused();
});
