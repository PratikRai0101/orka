import { AxeBuilder } from "@axe-core/playwright";
import {
  drawnAt,
  history,
  onboardingCalls,
  setOnboarding,
  signedOut,
  type ProjectRow,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, exact: true });
const proceed = (page: Page) =>
  page.getByRole("button", { name: "Choose what to share", exact: true });
const rows = (page: Page) => page.locator(".ob-projects__row");
const state = (page: Page) => page.locator(".ob-projects__state");
const toast = (page: Page) => page.getByRole("alert");
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const lastStep = async (page: Page) =>
  (await actions(page, "checkpoint")).at(-1)?.step;

async function open(page: Page, options: SignedOutOptions = {}) {
  await page.clock.setFixedTime(drawnAt);
  await signedOut(page, { step: "discover", ...options });
  await expect(
    heading(page, "Which projects do you want to add?"),
  ).toBeVisible();
}
const created: ProjectRow = {
  path: "/Users/alex/Developer/my-project",
  displayPath: "~/Developer/my-project",
  name: "my-project",
  sources: [],
};
const notes: ProjectRow = {
  path: "/Users/alex/Documents/notes",
  displayPath: "~/Documents/notes",
  name: "notes",
  sources: [],
};

test("finding lists projects from history, newest first, with a count that follows every tick", async ({
  page,
}) => {
  await open(page, { discover: history });
  await expect(heading(page, "Find your projects")).toBeVisible();
  await expect(proceed(page)).toBeDisabled();
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(page.getByText("0 of 7 selected")).toBeVisible();
  await expect(rows(page)).toHaveCount(7);
  await expect(rows(page).locator(".ob-projects__name")).toHaveText([
    "acme-web",
    "Orka Public",
    "acme-api",
    "design-system",
    "mobile-app",
    "infra",
    "docs-site",
  ]);
  await expect(rows(page).locator(".ob-projects__meta")).toHaveText([
    "~/Developer/acme-web · 48 sessions · 20m ago",
    "~/Developer/orka-public · 22 sessions · 2h ago",
    "~/Developer/acme-api · 31 sessions · Yesterday",
    "~/Developer/design-system · 9 sessions · 3d ago",
    "~/Code/mobile-app · 14 sessions · Dec 2",
    "~/Code/infra · 6 sessions · Nov 28",
    "~/Developer/docs-site · 3 sessions · Nov 21",
  ]);
  await expect(rows(page).first().getByRole("img")).toHaveCount(2);
  await expect(
    rows(page).nth(2).getByRole("img", { name: "Claude Code" }),
  ).toBeVisible();
  await expect(rows(page).nth(2).getByRole("img")).toHaveCount(1);
  await expect(proceed(page)).toBeDisabled();
  await expect(page.getByRole("searchbox")).toHaveCount(0);
  await expect(page.getByText(/select all|github|set up later/i)).toHaveCount(
    0,
  );
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);

  await page.getByRole("checkbox", { name: /acme-web/ }).check();
  await expect(page.getByText("1 of 7 selected")).toBeVisible();
  await expect(proceed(page)).toBeEnabled();
  await page.getByRole("checkbox", { name: /Orka Public/ }).focus();
  await page.keyboard.press("Space");
  await expect(page.getByText("2 of 7 selected")).toBeVisible();
  await page.keyboard.press("Space");
  await page.getByRole("checkbox", { name: /acme-web/ }).uncheck();
  await expect(page.getByText("0 of 7 selected")).toBeVisible();
  await expect(proceed(page)).toBeDisabled();
});

test("finding is shown inside the list block, with no dialog and no progress bar", async ({
  page,
}) => {
  await open(page, { discover: "pending" });
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(heading(page, "Finding your projects")).toBeVisible();
  await expect(page.getByRole("status")).toContainText(
    "Reading Claude Code and Codex history on this Mac.",
  );
  await expect(page.locator(".ob-projects .ob-spin")).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(page.getByRole("progressbar")).toHaveCount(0);
  await expect(page.getByText(/%/)).toHaveCount(0);
  await expect(proceed(page)).toBeDisabled();
});

test("the chosen projects are checked before sharing, and a failure can be tried again", async ({
  page,
}) => {
  await open(page, {
    step: "select",
    draft: { projects: history, selected: [history[1].path] },
    discover: history,
    review: "other",
  });
  await expect(page.getByText("1 of 7 selected")).toBeVisible();
  await proceed(page).click();
  await expect(toast(page)).toContainText("Couldn’t check your projects.");
  await expect(page.getByText("1 of 7 selected")).toBeVisible();
  await setOnboarding(page, { review: "" });
  await toast(page).getByRole("button", { name: "Try again" }).click();
  await expect.poll(() => lastStep(page)).toBe("sharing");
  expect((await actions(page, "review")).at(-1)).toEqual({
    paths: [history[1].path],
  });
});

test("back returns to setup choice", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "How will you use Thencee?")).toBeVisible();
});

test("a project that needs access cannot be ticked until access is given at its path", async ({
  page,
}) => {
  const blocked = history[2];
  await open(page, {
    step: "partial-access",
    draft: {
      reviewed: true,
      projects: history.map((row) =>
        row === blocked ? { ...row, readable: false } : row,
      ),
      selected: [blocked.path],
    },
    pick: blocked.path,
    access: "other",
  });
  const row = rows(page).filter({ hasText: "acme-api" });
  await expect(row.locator(".ob-projects__meta")).toHaveText(
    "~/Developer/acme-api · Needs access",
  );
  await expect(row.getByRole("checkbox")).toBeDisabled();
  await expect(row.getByRole("checkbox")).not.toBeChecked();
  await expect(row.getByRole("img")).toHaveCount(0);
  await expect(page.getByText("0 of 7 selected")).toBeVisible();
  await expect(proceed(page)).toBeDisabled();

  const give = page.getByRole("button", { name: "Give access to acme-api" });
  await give.click();
  await expect(toast(page)).toContainText(
    "Thencee still can’t read that folder.",
  );
  await expect(row.getByRole("checkbox")).toBeDisabled();

  await setOnboarding(page, { access: "" });
  await give.click();
  await expect(row.getByRole("checkbox")).toBeEnabled();
  await expect(give).toHaveCount(0);
  await expect(row.locator(".ob-projects__meta")).toHaveText(
    "~/Developer/acme-api · 31 sessions · Yesterday",
  );
  const [picker] = (await onboardingCalls(page, "plugin:dialog|open")).slice(
    -1,
  );
  expect(picker.options).toMatchObject({
    directory: true,
    defaultPath: blocked.path,
  });
  expect((await actions(page, "folder-access")).at(-1)).toEqual({
    path: blocked.path,
    expectedPath: blocked.path,
  });
  await expect(page.getByText("1 of 7 selected")).toBeVisible();
});

test("closing the folder picker without choosing leaves the row as it was", async ({
  page,
}) => {
  await open(page, {
    step: "partial-access",
    draft: {
      reviewed: true,
      projects: [{ ...history[2], readable: false }],
      selected: [],
    },
    pick: null,
  });
  await page.getByRole("button", { name: /Give access/ }).click();
  await expect(page.getByRole("button", { name: /Give access/ })).toBeEnabled();
  await expect(toast(page).locator(".ob-toast")).toHaveCount(0);
  expect(await actions(page, "folder-access")).toHaveLength(0);
});

test("with nothing found, a folder that already exists can be added", async ({
  page,
}) => {
  await open(page, {
    discover: [],
    pick: [notes.path],
    folders: { [notes.path]: [notes] },
  });
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(heading(page, "No projects found")).toBeVisible();
  await expect(proceed(page)).toBeDisabled();
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await state(page).getByRole("button", { name: "Add a folder" }).click();
  await expect(page.getByText("1 of 1 selected")).toBeVisible();
  await expect(rows(page).locator(".ob-projects__meta")).toHaveText(
    "~/Documents/notes",
  );
  await expect(proceed(page)).toBeEnabled();
});

test("creating a project makes the folder and lists it selected", async ({
  page,
}) => {
  await open(page, {
    step: "empty",
    pick: "/Users/alex/Code",
    folders: { "/Users/alex/Code/billing": [] },
  });
  await state(page).getByRole("button", { name: "Create a project" }).click();
  const dialog = page.getByRole("dialog", { name: "Create a project" });
  await expect(dialog).toContainText(
    "Thencee makes this folder on your Mac and names the project after it.",
  );
  const name = dialog.getByRole("textbox", { name: "Name" });
  await expect(name).toHaveValue("my-project");
  await expect(
    dialog.getByRole("button", { name: "Where Developer" }),
  ).toBeVisible();
  await expect(dialog).toHaveCSS("opacity", "1");
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await name.fill("  ");
  await expect(dialog.getByRole("button", { name: "Create" })).toBeDisabled();
  await name.fill("billing");
  await dialog.getByRole("button", { name: "Where Developer" }).click();
  await expect(
    dialog.getByRole("button", { name: "Where Code" }),
  ).toBeVisible();
  await name.press("Enter");
  await expect(dialog).toHaveCount(0);
  await expect(page.getByText("1 of 1 selected")).toBeVisible();
  await expect(rows(page).locator(".ob-projects__name")).toHaveText("billing");
  await expect(rows(page).locator(".ob-projects__meta")).toHaveText(
    "/Users/alex/Code/billing · New folder",
  );
  await expect(rows(page).getByRole("img")).toHaveCount(0);
  await expect(rows(page).getByRole("checkbox")).toBeChecked();
  await expect(proceed(page)).toBeEnabled();
  expect(await actions(page, "create-folder")).toEqual([
    { name: "billing", parent: "/Users/alex/Code" },
  ]);
  expect((await actions(page, "checkpoint")).at(-1)).toMatchObject({
    step: "select",
    selected: ["/Users/alex/Code/billing"],
    projects: [{ created: true, folderPick: true, readable: true }],
  });
});

test("a created project reads as drawn when the folder is under the home folder", async ({
  page,
}) => {
  await open(page, { step: "empty", folders: { [created.path]: [created] } });
  await state(page).getByRole("button", { name: "Create a project" }).click();
  await page.getByRole("button", { name: "Create", exact: true }).click();
  await expect(rows(page).locator(".ob-projects__meta")).toHaveText(
    "~/Developer/my-project · New folder",
  );
});

test("cancelling leaves nothing created", async ({ page }) => {
  await open(page, { step: "empty" });
  const opener = state(page).getByRole("button", { name: "Create a project" });
  await opener.click();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(heading(page, "No projects found")).toBeVisible();
  await opener.click();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(opener).toBeFocused();
  expect(await actions(page, "create-folder")).toHaveLength(0);
});

for (const [problem, message] of [
  ["exists", "A folder with that name is already there."],
  ["place", "Thencee can’t make a folder there."],
  ["name", "That name can’t be used for a folder."],
  ["other", "Couldn’t create the project."],
] as const)
  test(`a folder that cannot be made (${problem}) says why and keeps the name for another try`, async ({
    page,
  }) => {
    await open(page, { step: "empty", create: problem });
    await state(page).getByRole("button", { name: "Create a project" }).click();
    await page.getByRole("textbox", { name: "Name" }).fill("billing");
    await page.getByRole("button", { name: "Create", exact: true }).click();
    await expect(page.getByRole("dialog")).toHaveCount(0);
    await expect(toast(page)).toContainText(message);
    await expect(heading(page, "No projects found")).toBeVisible();
    await toast(page).getByRole("button", { name: "Try again" }).click();
    await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue(
      "billing",
    );
  });

test("unreadable history offers System Settings or a folder", async ({
  page,
}) => {
  await open(page, { discover: null });
  await page.getByRole("button", { name: "Find projects" }).click();
  await expect(heading(page, "Can’t read your coding history")).toBeVisible();
  await expect(state(page)).toContainText(
    "Allow access in Privacy & Security, or add a folder.",
  );
  await expect(
    state(page).getByRole("button", { name: "Add a folder" }),
  ).toBeEnabled();
  await expect(proceed(page)).toBeDisabled();
  await page.getByRole("button", { name: "Open System Settings" }).click();
  await expect
    .poll(() => actions(page, "open-settings"))
    .toEqual([{ kind: "privacy" }]);
});

test("a folder that cannot be read can be tried again after access is allowed", async ({
  page,
}) => {
  await open(page, {
    step: "empty",
    pick: [notes.path],
    folders: { [notes.path]: null },
  });
  await state(page).getByRole("button", { name: "Add a folder" }).click();
  await expect(heading(page, "This folder needs access")).toBeVisible();
  await expect(state(page)).toContainText(
    "Allow Thencee to read it in System Settings.",
  );
  await setOnboarding(page, { folders: { [notes.path]: [notes] } });
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("1 of 1 selected")).toBeVisible();
  expect(
    (await actions(page, "discover")).filter((input) => input.path).length,
  ).toBe(2);
});
