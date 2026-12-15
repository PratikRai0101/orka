import { AxeBuilder } from "@axe-core/playwright";
import {
  history,
  onboardingCalls,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const web = history.find(({ name }) => name === "acme-web")!;
const api = history.find(({ name }) => name === "acme-api")!;
const proceed = (page: Page) =>
  page.getByRole("button", { name: "Connect agents", exact: true });
const toggle = (page: Page, name: string) =>
  page.getByRole("switch", { name, exact: true });
const place = (page: Page, group: string, name: string) =>
  page.getByRole("radiogroup", { name: group }).getByRole("radio", { name });
const saved = async (page: Page) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === "checkpoint")
    .map((args) => args.input as Record<string, unknown>)
    .at(-1);

async function open(page: Page, options: SignedOutOptions = {}) {
  await signedOut(page, {
    step: "sharing",
    ...options,
    draft: {
      setup: "team",
      projects: history,
      selected: [web.path],
      ...options.draft,
    },
  });
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}

test("three types are listed, each with a switch and a place, and no plans", async ({
  page,
}) => {
  await open(page);
  await expect(
    page.getByRole("heading", { name: "What should your team see?" }),
  ).toBeVisible();
  await expect(page.locator(".ob-share__label")).toHaveText([
    "Sessions",
    "Skills",
    "Memories",
  ]);
  await expect(page.getByText("Plans")).toHaveCount(0);
  await expect(page.getByRole("switch")).toHaveCount(3);
  for (const name of ["sessions", "skills", "memories"])
    await expect(toggle(page, `Share ${name}`)).toBeChecked();
  await expect(place(page, "Where sessions go", "Private cloud")).toBeChecked();
  await expect(place(page, "Where skills go", "Team shared")).toBeChecked();
  await expect(place(page, "Where memories go", "Team shared")).toBeChecked();
  await expect(page.getByText("Goes to")).toHaveCount(0);
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);

  await place(page, "Where sessions go", "Team shared").click();
  await expect(place(page, "Where sessions go", "Team shared")).toBeChecked();
  await place(page, "Where skills go", "Team shared").focus();
  await page.keyboard.press("ArrowLeft");
  await expect(place(page, "Where skills go", "Private cloud")).toBeChecked();
  await expect(place(page, "Where skills go", "Private cloud")).toBeFocused();
  await expect
    .poll(async () => (await saved(page))?.share)
    .toEqual({
      session: { on: true, to: "team" },
      skill: { on: true, to: "private" },
      memory: { on: true, to: "team" },
    });
});

test("a type that is off keeps its place but cannot change it, and all off warns without blocking", async ({
  page,
}) => {
  await open(page);
  await toggle(page, "Share sessions").click();
  await expect(toggle(page, "Share sessions")).not.toBeChecked();
  await expect(place(page, "Where sessions go", "Private cloud")).toBeChecked();
  await expect(place(page, "Where sessions go", "Team shared")).toBeDisabled();
  await expect(page.getByText("Sharing is off")).toHaveCount(0);
  await toggle(page, "Share skills").focus();
  await page.keyboard.press("Space");
  await toggle(page, "Share memories").click();
  const warning = page
    .getByRole("status")
    .filter({ hasText: "Sharing is off" });
  await expect(warning).toContainText(
    "Agents you connect will have no library to use. Turn on at least one.",
  );
  await expect(proceed(page)).toBeEnabled();
  expect(
    (await warning.boundingBox())!.y <
      (await page.locator(".ob-share__list").boundingBox())!.y,
  ).toBe(true);
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await proceed(page).click();
  await expect.poll(async () => (await saved(page))?.step).toBe("syncing");
  expect((await saved(page))?.share).toEqual({
    session: { on: false, to: "private" },
    skill: { on: false, to: "team" },
    memory: { on: false, to: "team" },
  });
});

test("a solo account only has the private cloud", async ({ page }) => {
  await open(page, { draft: { setup: "solo" } });
  await expect(
    page.getByRole("heading", { name: "What should Thencee sync?" }),
  ).toBeVisible();
  await expect(page.getByRole("radiogroup")).toHaveCount(0);
  await expect(page.getByText("Private cloud")).toHaveCount(3);
  await expect(page.getByText("Team shared")).toHaveCount(0);
  await expect(page.getByRole("switch")).toHaveCount(3);
});

test("a server without a private cloud only offers the team", async ({
  page,
}) => {
  await open(page, { draft: { privateCloud: false } });
  await expect(page.getByRole("radiogroup")).toHaveCount(0);
  await expect(page.getByText("Team shared")).toHaveCount(3);
  await expect(page.getByText("Private cloud")).toHaveCount(0);
});

test("set per project gives each project its own rows", async ({ page }) => {
  await open(page, { draft: { selected: [web.path, api.path] } });
  await page.getByRole("button", { name: "Set per project" }).click();
  await expect(page.getByRole("heading", { level: 2 })).toHaveText([
    "acme-web",
    "acme-api",
  ]);
  await expect(page.getByRole("switch")).toHaveCount(6);
  await toggle(page, "Share sessions for acme-api").click();
  await place(page, "Where skills go for acme-api", "Private cloud").click();
  await expect(toggle(page, "Share sessions for acme-web")).toBeChecked();
  await expect(
    place(page, "Where skills go for acme-web", "Team shared"),
  ).toBeChecked();
  await expect
    .poll(async () => (await saved(page))?.shareEach)
    .toMatchObject({
      [web.path]: { session: { on: true, to: "private" } },
      [api.path]: {
        session: { on: false, to: "private" },
        skill: { on: true, to: "private" },
      },
    });
  expect((await saved(page))?.perProject).toBe(true);
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await page.getByRole("button", { name: "Same for all projects" }).click();
  await expect(page.getByRole("switch")).toHaveCount(3);
  await expect(toggle(page, "Share sessions")).toBeChecked();
});

const returning = {
  catalog: [
    { id: "p-web", name: "acme-web", role: "owner" },
    { id: "p-team", name: "acme-web team", role: "member" },
  ],
  matches: {
    [web.path]: { suggestedId: "p-web" },
    [api.path]: { suggestedId: null },
  },
};

test("folders sharing one project use one effective sharing choice", async ({
  page,
}) => {
  await open(page, {
    draft: {
      selected: [web.path, api.path],
      catalog: returning.catalog,
      choices: { [web.path]: "p-web", [api.path]: "p-web" },
    },
  });
  await page.getByRole("button", { name: "Set per project" }).click();
  await toggle(page, "Share sessions for acme-api").click();
  await expect(toggle(page, "Share sessions for acme-web")).not.toBeChecked();
  await expect(toggle(page, "Share sessions for acme-api")).not.toBeChecked();
  await place(page, "Where skills go for acme-api", "Private cloud").click();
  await expect(
    place(page, "Where skills go for acme-web", "Private cloud"),
  ).toBeChecked();
  await expect
    .poll(async () => (await saved(page))?.shareEach)
    .toMatchObject({
      [web.path]: { skill: { on: true, to: "private" } },
      [api.path]: { skill: { on: true, to: "private" } },
    });
});

test("a returning account sees where each folder goes and is never asked to choose", async ({
  page,
}) => {
  await open(page, {
    step: "select",
    discover: history,
    draft: { selected: [web.path, api.path] },
    reviewed: returning,
  });
  await page.getByRole("button", { name: "Choose what to share" }).click();
  await expect(
    page.getByRole("heading", { name: "What should your team see?" }),
  ).toBeVisible();
  await expect(page.getByText("Goes to")).toHaveCount(2);
  const pill = page.getByRole("button", { name: "acme-web goes to acme-web" });
  await expect(pill).toBeVisible();
  await expect(
    page.getByRole("button", { name: "acme-api goes to New project" }),
  ).toBeVisible();
  await expect(proceed(page)).toBeEnabled();
  expect((await saved(page))?.choices).toEqual({
    [web.path]: "p-web",
    [api.path]: "new",
  });

  await pill.click();
  const menu = page.getByRole("menu", { name: "Where acme-web goes" });
  await expect(menu.getByRole("menuitemradio")).toHaveText([
    "acme-web · Owner",
    "acme-web team · Teammate",
    "Create a separate project",
  ]);
  await expect(
    menu.getByRole("menuitemradio", { name: "acme-web · Owner" }),
  ).toBeFocused();
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await page.keyboard.press("ArrowDown");
  await page.keyboard.press("Enter");
  await expect(menu).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "acme-web goes to acme-web team" }),
  ).toBeFocused();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Escape");
  await expect(menu).toHaveCount(0);
  await page
    .getByRole("button", { name: "acme-web goes to acme-web team" })
    .click();
  await menu
    .getByRole("menuitemradio", { name: "Create a separate project" })
    .click();
  await expect(
    page.getByRole("button", { name: "acme-web goes to New project" }),
  ).toBeVisible();
  await expect
    .poll(async () => (await saved(page))?.choices)
    .toEqual({ [web.path]: "new", [api.path]: "new" });
  await expect(proceed(page)).toBeEnabled();
});

test("back returns to the project list with its ticks", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByText("1 of 7 selected")).toBeVisible();
});
