import { AxeBuilder } from "@axe-core/playwright";
import {
  onboardingCalls,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const pixel =
  "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR4nGMQMgn7DwAClAGcHVtGXwAAAABJRU5ErkJggg==";
const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, exact: true });
const advance = (page: Page) =>
  page.getByRole("button", { name: "Choose setup", exact: true });
const nameField = (page: Page) => page.getByRole("textbox", { name: "Name" });
const chip = (page: Page, name: string, group: string) =>
  page
    .getByRole("group", { name: group })
    .getByRole("button", { name, exact: true });
const toast = (page: Page) => page.getByRole("alert");
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);

async function profile(page: Page, options: SignedOutOptions = {}) {
  await signedOut(page, { step: "profile", ...options });
  await expect(heading(page, "Who are you?")).toBeVisible();
  await expect(
    page.getByRole("button", { name: /^(Add|Change) photo$/ }),
  ).toBeEnabled();
}
async function setup(page: Page, options: SignedOutOptions = {}) {
  await signedOut(page, { step: "setup", ...options });
  await expect(page.getByRole("radiogroup")).toBeVisible();
}
const invites = [
  {
    projectId: "11111111-1111-4111-8111-111111111111",
    projectName: "acme-web",
    inviterName: "Maya",
    members: 4,
  },
  {
    projectId: "22222222-2222-4222-8222-222222222222",
    projectName: "design-system",
    inviterName: "Sam",
    members: 1,
  },
];

test("profile needs a name, a role and an agent, and saves several agents with an optional company", async ({
  page,
}) => {
  await profile(page);
  await expect(advance(page)).toBeDisabled();
  await nameField(page).fill("Alex Levinson");
  await expect(advance(page)).toBeDisabled();
  await chip(page, "Developer", "Role").click();
  await expect(advance(page)).toBeDisabled();
  await chip(page, "Claude Code", "Agents you use").click();
  await expect(advance(page)).toBeEnabled();
  await chip(page, "Codex", "Agents you use").click();
  await chip(page, "Zed", "Agents you use").click();
  await chip(page, "Zed", "Agents you use").click();
  await expect(chip(page, "Codex", "Agents you use")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await expect(chip(page, "Zed", "Agents you use")).toHaveAttribute(
    "aria-pressed",
    "false",
  );
  await chip(page, "Designer", "Role").click();
  await expect(chip(page, "Developer", "Role")).toHaveAttribute(
    "aria-pressed",
    "false",
  );
  await page.getByLabel("Upload profile photo").setInputFiles({
    name: "avatar.png",
    mimeType: "image/png",
    buffer: Buffer.from(pixel, "base64"),
  });
  await expect(
    page.getByRole("button", { name: "Change photo" }),
  ).toBeEnabled();
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await advance(page).click();
  await expect(heading(page, "How will you use Thencee?")).toBeVisible();
  const [saved] = await actions(page, "save-profile");
  expect(saved).toMatchObject({
    displayName: "Alex Levinson",
    jobRole: "design",
    agents: ["claude-code", "codex"],
    company: "",
    avatarUrl: null,
  });
  expect(saved.avatarData).toMatch(/^data:image\/png;base64,/);
  expect((await actions(page, "checkpoint")).at(-1)).toMatchObject({
    step: "setup",
  });
});

test("profile opens with what the account already has and sends the company", async ({
  page,
}) => {
  await profile(page, {
    profile: {
      displayName: "Alex Levinson",
      jobRole: "engineering",
      agents: ["codex"],
      company: "Acme Inc.",
    },
  });
  await expect(nameField(page)).toHaveValue("Alex Levinson");
  await expect(chip(page, "Developer", "Role")).toHaveAttribute(
    "aria-pressed",
    "true",
  );
  await expect(page.getByRole("textbox", { name: "Company" })).toHaveValue(
    "Acme Inc.",
  );
  await nameField(page).press("Enter");
  await expect(heading(page, "How will you use Thencee?")).toBeVisible();
  expect((await actions(page, "save-profile"))[0]).toMatchObject({
    agents: ["codex"],
    company: "Acme Inc.",
  });
});

test("an empty name is reported in the footer and nothing is saved", async ({
  page,
}) => {
  await profile(page, {
    profile: { jobRole: "engineering", agents: ["codex"] },
  });
  await expect(advance(page)).toHaveAttribute("aria-disabled", "true");
  await nameField(page).press("Enter");
  await expect(toast(page)).toContainText("Enter your name.");
  await expect(nameField(page)).toBeFocused();
  const box = await toast(page).locator(".ob-toast").boundingBox();
  expect(box?.x).toBe(40);
  expect(box?.y).toBe(726);
  expect(await actions(page, "save-profile")).toHaveLength(0);
  await nameField(page).fill("Alex");
  await expect(toast(page).locator(".ob-toast")).toHaveCount(0);
  await expect(advance(page)).not.toHaveAttribute("aria-disabled", "true");
});

test("a failed save keeps the edits and can be tried again from the toast", async ({
  page,
}) => {
  await profile(page, {
    profile: {
      displayName: "Alex",
      jobRole: "engineering",
      agents: ["codex"],
    },
    saveProfile: "other",
  });
  await advance(page).click();
  await expect(toast(page)).toContainText("Couldn’t save your profile.");
  await expect(nameField(page)).toHaveValue("Alex");
  await expect(heading(page, "Who are you?")).toBeVisible();
  await setOnboarding(page, { saveProfile: "" });
  await toast(page).getByRole("button", { name: "Try again" }).click();
  await expect(heading(page, "How will you use Thencee?")).toBeVisible();
  expect(await actions(page, "save-profile")).toHaveLength(2);
});

test("a server that cannot store role and agents says so and needs only a name", async ({
  page,
}) => {
  await profile(page, { profile: { agentsSupported: false } });
  await expect(
    page.getByText("This server needs an update to save your role and agents."),
  ).toBeVisible();
  await expect(advance(page)).toBeDisabled();
  await nameField(page).fill("Alex");
  await expect(advance(page)).toBeEnabled();
  await advance(page).click();
  await expect(heading(page, "How will you use Thencee?")).toBeVisible();
});

test("with no invite, setup offers only team or solo and remembers the choice", async ({
  page,
}) => {
  await setup(page);
  await expect(heading(page, "How will you use Thencee?")).toBeVisible();
  await expect(page.getByRole("radio")).toHaveText([
    /With my team/,
    /Just for me/,
  ]);
  await expect(page.getByText(/invite/i)).toHaveCount(0);
  await expect(page.getByText("Shared memories")).toBeVisible();
  const proceed = page.getByRole("button", { name: "Choose projects" });
  await expect(proceed).toBeDisabled();
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  await page.getByRole("radio", { name: /With my team/ }).focus();
  await page.keyboard.press("ArrowDown");
  await expect(page.getByRole("radio", { name: /Just for me/ })).toBeChecked();
  await expect(page.getByRole("radio", { name: /Just for me/ })).toBeFocused();
  await proceed.click();
  await expect(heading(page, "How will you use Thencee?")).toBeHidden();
  expect((await actions(page, "checkpoint")).at(-1)).toMatchObject({
    step: "discover",
    setup: "solo",
  });
});

test("back returns to the profile", async ({ page }) => {
  await setup(page);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "Who are you?")).toBeVisible();
});

test("pending invites come first, each can be chosen, and the button names it", async ({
  page,
}) => {
  await setup(page, { invites });
  await expect(heading(page, "Where do you want to start?")).toBeVisible();
  await expect(page.getByRole("radio")).toHaveText([
    /acme-web.*Invited by Maya · 4 teammates/,
    /design-system.*Invited by Sam · 1 teammate$/,
    /With my team/,
    /Just for me/,
  ]);
  await expect(page.getByText("You’re invited")).toBeVisible();
  await expect(page.getByText("Or start your own")).toBeVisible();
  await expect(page.getByText("Shared memories")).toHaveCount(0);
  await expect(page.getByRole("radio", { name: /acme-web/ })).toBeChecked();
  await expect(
    page.getByRole("button", { name: "Join acme-web" }),
  ).toBeEnabled();
  await page.getByRole("radio", { name: /design-system/ }).click();
  await expect(
    page.getByRole("button", { name: "Join design-system" }),
  ).toBeEnabled();
  await page.getByRole("radio", { name: /With my team/ }).click();
  await expect(
    page.getByRole("button", { name: "Choose projects" }),
  ).toBeEnabled();
  await page.getByRole("radio", { name: /design-system/ }).click();
  await page.getByRole("button", { name: "Join design-system" }).click();
  await expect
    .poll(() => actions(page, "accept-invite"))
    .toEqual([{ projectId: invites[1].projectId }]);
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
  expect((await actions(page, "checkpoint")).at(-1)).toMatchObject({
    joinedProjectId: invites[1].projectId,
    at: "agents",
  });
  expect(await actions(page, "complete")).toHaveLength(0);
});

test("a failed join stays on setup and can be tried again", async ({
  page,
}) => {
  await setup(page, { invites, accept: "other" });
  await page.getByRole("button", { name: "Join acme-web" }).click();
  await expect(toast(page)).toContainText("Couldn’t join acme-web.");
  await expect(heading(page, "Where do you want to start?")).toBeVisible();
  await setOnboarding(page, { accept: "" });
  await toast(page).getByRole("button", { name: "Try again" }).click();
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
});
