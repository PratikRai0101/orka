import {
  history,
  savedDraft,
  setOnboarding,
  signedOut,
} from "./fixtures/onboarding-2.js";
import {
  actions,
  agentRow,
  button,
  checklist,
  chip,
  connectClaude,
  controls,
  fillProfile,
  heading,
  inviteTeammates,
  paths,
  person,
  pickProjects,
  picked,
  reopen,
  saveProfile,
  signIn,
  start,
  teammates,
  titles,
  walk,
  type Path,
  type Screen,
} from "./fixtures/onboarding-walk.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const back = (page: Page) => button(page, "Back").click();
const team = (page: Page) => page.getByRole("radio", { name: /With my team/ });
const toggle = (page: Page, name: string) =>
  page.getByRole("switch", { name, exact: true });
const place = (page: Page, group: string, name: string) =>
  page.getByRole("radiogroup", { name: group }).getByRole("radio", { name });
const invited = (page: Page) => page.locator(".ob-invited__email");
const pickedPaths = history
  .filter(({ name }) => picked.includes(name))
  .map(({ path }) => path);

async function expectProfile(page: Page) {
  await expect(heading(page, titles.profile)).toBeVisible();
  await expect(page.getByRole("textbox", { name: "Name" })).toHaveValue(
    person.name,
  );
  await expect(chip(page, "Role", "Developer")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  for (const agent of ["Claude Code", "Codex"])
    await expect(chip(page, "Agents you use", agent)).toHaveAttribute(
      "aria-pressed",
      "true",
    );
  await expect(page.getByRole("textbox", { name: "Company" })).toHaveValue(
    person.company,
  );
}
async function expectPicked(page: Page) {
  await expect(heading(page, titles.projects)).toBeVisible();
  await expect(page.getByText(`${picked.length} of 7 selected`)).toBeVisible();
  for (const name of picked)
    await expect(
      page.getByRole("checkbox", { name: new RegExp(name) }),
    ).toBeChecked();
}
async function changeSharing(page: Page) {
  await toggle(page, "Share sessions").click();
  await place(page, "Where skills go", "Private cloud").click();
}
async function expectSharing(page: Page) {
  await expect(heading(page, titles.sharing)).toBeVisible();
  await expect(toggle(page, "Share sessions")).not.toBeChecked();
  await expect(toggle(page, "Share skills")).toBeChecked();
  await expect(place(page, "Where skills go", "Private cloud")).toBeChecked();
  await expect(place(page, "Where memories go", "Team shared")).toBeChecked();
}
const expectClaude = (page: Page) =>
  expect(agentRow(page, "Claude Code", "Local")).toContainText("Connected");

const eleven: Screen[] = [
  "sign_in",
  "profile",
  "setup",
  "projects",
  "sharing",
  "agents",
  "prompt",
  "invite",
  "welcome",
  "home",
  "background_sync",
];
const walks: [string, Path, Screen[]][] = [
  ["a team account with a scanned project", paths.team, eleven],
  [
    "a “Just for me” account, which skips only Invite team,",
    paths.solo,
    eleven.filter((screen) => screen !== "invite"),
  ],
  [
    "an invited account, which joins on Setup choice and skips projects, sharing and Invite team,",
    paths.invited,
    eleven.filter(
      (screen) => !["projects", "sharing", "invite"].includes(screen),
    ),
  ],
];

for (const [who, path, order] of walks)
  test(`${who} walks from sign-in to the background sync modal in order`, async ({
    page,
  }) => {
    test.slow();
    await start(page, path);
    const seen: Screen[] = [];
    await walk(page, path, async (screen) => {
      if (seen.at(-1) !== screen) seen.push(screen);
    });
    expect(seen).toEqual(order);
    expect(await actions(page, "complete")).toHaveLength(1);
  });

test("Back on each step of the team path returns to the step before with every earlier choice in place", async ({
  page,
}) => {
  test.slow();
  await start(page, paths.team);
  await signIn(page, paths.team);
  await expect(heading(page, titles.profile)).toBeVisible();
  await fillProfile(page);
  await saveProfile(page);

  await expect(heading(page, titles.setup)).toBeVisible();
  await back(page);
  await expectProfile(page);
  await saveProfile(page);
  await team(page).click();
  await button(page, "Choose projects").click();

  await expect(heading(page, titles.projects)).toBeVisible();
  await back(page);
  await expect(heading(page, titles.setup)).toBeVisible();
  await expect(team(page)).toBeChecked();
  await button(page, "Choose projects").click();
  await expect(heading(page, titles.projects)).toBeVisible();
  await pickProjects(page);
  await button(page, "Choose what to share").click();

  await expect(heading(page, titles.sharing)).toBeVisible();
  await changeSharing(page);
  await back(page);
  await expectPicked(page);
  await button(page, "Choose what to share").click();
  await expectSharing(page);
  await button(page, "Connect agents").click();

  await expect(heading(page, titles.agents)).toBeVisible();
  await connectClaude(page);
  await back(page);
  await expectSharing(page);
  await button(page, "Connect agents").click();
  await expectClaude(page);
  await button(page, "Try a prompt").click();

  await expect(heading(page, titles.prompt)).toBeVisible();
  await back(page);
  await expect(heading(page, titles.agents)).toBeVisible();
  await expectClaude(page);
  await button(page, "Try a prompt").click();
  await button(page, "Invite team").click();

  await expect(heading(page, titles.invite)).toBeVisible();
  await inviteTeammates(page);
  await back(page);
  await expect(heading(page, titles.prompt)).toBeVisible();
  await button(page, "Invite team").click();
  await expect(invited(page)).toHaveText(teammates);
  await button(page, "Finish setup").click();

  await expect(heading(page, titles.welcome)).toBeVisible();
  await back(page);
  await expect(heading(page, titles.invite)).toBeVisible();
  await expect(invited(page)).toHaveText(teammates);
  await button(page, "Finish setup").click();
  await button(page, "Open Thencee").click();
  await expect(checklist(page)).toBeVisible();
  expect(await actions(page, "save-profile")).toHaveLength(2);
  expect(await actions(page, "batch-sync")).toHaveLength(1);
  expect(await actions(page, "complete")).toHaveLength(1);
});

test("quitting on any step and reopening opens that step again with the same choices", async ({
  page,
}) => {
  test.slow();
  await start(page, paths.team);
  await signIn(page, paths.team);
  await expect(heading(page, titles.profile)).toBeVisible();
  await reopen(page);
  await expect(heading(page, titles.profile)).toBeVisible();
  await fillProfile(page);
  await saveProfile(page);

  await expect(heading(page, titles.setup)).toBeVisible();
  await reopen(page);
  await expect(heading(page, titles.setup)).toBeVisible();
  await back(page);
  await expectProfile(page);
  await saveProfile(page);
  await team(page).click();
  await button(page, "Choose projects").click();

  await expect(heading(page, titles.projects)).toBeVisible();
  await pickProjects(page);
  await expect
    .poll(async () => (await savedDraft(page))?.selected)
    .toEqual(pickedPaths);
  await reopen(page);
  await expectPicked(page);
  await button(page, "Choose what to share").click();

  await expect(heading(page, titles.sharing)).toBeVisible();
  await changeSharing(page);
  await expect
    .poll(async () => (await savedDraft(page))?.share)
    .toMatchObject({ session: { on: false }, skill: { to: "private" } });
  await reopen(page);
  await expectSharing(page);
  await button(page, "Connect agents").click();

  await expect(heading(page, titles.agents)).toBeVisible();
  await connectClaude(page);
  await reopen(page);
  await expect(heading(page, titles.agents)).toBeVisible();
  await expectClaude(page);
  await button(page, "Try a prompt").click();

  await expect(heading(page, titles.prompt)).toBeVisible();
  await expect.poll(async () => (await savedDraft(page))?.at).toBe("prompt");
  await reopen(page);
  await expect(heading(page, titles.prompt)).toBeVisible();
  await button(page, "Invite team").click();

  await expect(heading(page, titles.invite)).toBeVisible();
  await inviteTeammates(page);
  await reopen(page);
  await expect(heading(page, titles.invite)).toBeVisible();
  await expect(invited(page)).toHaveText(teammates);
  await button(page, "Finish setup").click();

  await expect(heading(page, titles.welcome)).toBeVisible();
  await expect.poll(async () => (await savedDraft(page))?.at).toBe("welcome");
  await reopen(page);
  await expect(heading(page, titles.welcome)).toBeVisible();
  await button(page, "Open Thencee").click();
  await expect(checklist(page)).toBeVisible();
  expect(await savedDraft(page)).toMatchObject({
    setup: "team",
    selected: pickedPaths,
    share: { session: { on: false }, skill: { on: true, to: "private" } },
  });
});

test("no screen offers Set up later, and the only skips are Skip on Connect agents and Do this later on Try a prompt", async ({
  page,
}) => {
  test.slow();
  const screens: string[] = [];
  const offered: Record<string, Set<string>> = {};
  for (const path of [
    { ...paths.team, prompt: "later" } satisfies Path,
    paths.solo,
    paths.invited,
  ]) {
    const tab = await page.context().newPage();
    await start(tab, path);
    await walk(tab, path, async (screen) => {
      screens.push(await tab.locator("body").ariaSnapshot());
      for (const control of await controls(tab))
        (offered[screen] ??= new Set()).add(control);
    });
    await tab.close();
  }
  expect(Object.keys(offered)).toEqual([
    "sign_in",
    "profile",
    "setup",
    "projects",
    "sharing",
    "agents",
    "prompt",
    "invite",
    "welcome",
    "home",
    "background_sync",
  ]);
  expect(
    screens.filter((screen) => /set up later|resume setup/i.test(screen)),
  ).toEqual([]);
  expect(
    Object.entries(offered)
      .filter(([screen]) => screen !== "home" && screen !== "background_sync")
      .flatMap(([screen, found]) =>
        [...found]
          .filter((control) => /skip|later|not now/i.test(control))
          .map((control) => `${screen}: ${control}`),
      ),
  ).toEqual(["agents: button Skip", "prompt: button Do this later"]);
});

test("Pick a project cannot be passed with no project picked or created, and sharing does not start without one", async ({
  page,
}) => {
  test.slow();
  await start(page, paths.team, { discover: [] });
  await signIn(page, paths.team);
  await expect(heading(page, titles.profile)).toBeVisible();
  await fillProfile(page);
  await saveProfile(page);
  await team(page).click();
  await button(page, "Choose projects").click();

  const proceed = button(page, "Choose what to share");
  await expect(heading(page, titles.projects)).toBeVisible();
  await expect(proceed).toBeDisabled();
  await button(page, "Find projects").click();
  await expect(heading(page, "No projects found")).toBeVisible();
  await expect(proceed).toBeDisabled();
  await page
    .locator(".ob-projects__state")
    .getByRole("button", { name: "Create a project" })
    .click();
  await page.getByRole("button", { name: "Cancel" }).click();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await expect(proceed).toBeDisabled();

  await setOnboarding(page, { discover: history });
  await back(page);
  await expect(team(page)).toBeChecked();
  await button(page, "Choose projects").click();
  await button(page, "Find projects").click();
  await expect(page.getByText("0 of 7 selected")).toBeVisible();
  await expect(proceed).toBeDisabled();
  const web = page.getByRole("checkbox", { name: /acme-web/ });
  await web.check();
  await expect(proceed).toBeEnabled();
  await web.uncheck();
  await expect(page.getByText("0 of 7 selected")).toBeVisible();
  await expect(proceed).toBeDisabled();
  expect(await actions(page, "review")).toEqual([]);

  await signedOut(page, {
    step: "sharing",
    draft: { setup: "team", projects: history, selected: [] },
  });
  await expect(heading(page, titles.sharing)).toBeVisible();
  await button(page, "Connect agents").click();
  await expect(page.getByRole("alert")).toBeVisible();
  await expect(heading(page, titles.sharing)).toBeVisible();
  expect(await actions(page, "batch-sync")).toEqual([]);
  expect(await actions(page, "adjust")).toEqual([]);
  expect(await actions(page, "complete")).toEqual([]);
});
