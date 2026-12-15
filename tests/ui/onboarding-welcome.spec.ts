import { AxeBuilder } from "@axe-core/playwright";
import {
  history,
  onboardingCalls,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const acmeWeb = history.find(({ name }) => name === "acme-web")!;
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const usage = async (page: Page) =>
  (await onboardingCalls(page, "record_desktop_usage")).flatMap(
    (args) => args.events as string[],
  );
const welcome = (page: Page) =>
  page.getByRole("heading", { name: "Welcome to Thencee", level: 1 });
const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, level: 1 });

async function open(page: Page, draft: Record<string, unknown>) {
  await signedOut(page, {
    step: "syncing",
    hosted: { connected: ["claude"] },
    draft: {
      setup: "team",
      reviewed: true,
      projects: [{ ...acmeWeb, projectId: "acme-web" }],
      selected: [acmeWeb.path],
      ...draft,
    },
  } satisfies SignedOutOptions);
}

test("Finish setup on Invite opens Welcome, which says what Thencee does and has no accessibility violations", async ({
  page,
}) => {
  await open(page, { at: "invite" });
  await page.getByRole("button", { name: "Finish setup" }).click();
  await expect(welcome(page)).toBeFocused();
  for (const [title, body] of [
    [
      "Switch agents, keep your library",
      "Available in every agent you connect.",
    ],
    ["Always up to date", "Syncs as your team shares."],
    ["Stay aligned with your team", "See what your teammates share."],
  ])
    await expect(
      page.locator(".ob-welcome__section").filter({
        has: page.getByRole("heading", { name: title, level: 2 }),
      }),
    ).toContainText(body);
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
  expect(await actions(page, "complete")).toEqual([]);
});

test("Back on Welcome returns to the step the person came from", async ({
  page,
}) => {
  await open(page, { at: "welcome" });
  await expect(welcome(page)).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "Who’s on your team?")).toBeVisible();

  await page.getByRole("button", { name: "Finish setup" }).click();
  await expect(welcome(page)).toBeVisible();
  expect((await actions(page, "adjust")).map(({ at }) => at)).toEqual([
    "invite",
    "welcome",
  ]);
});

test("someone setting up just for themselves reaches Welcome from Try a prompt and goes back to it", async ({
  page,
}) => {
  await open(page, { setup: "solo", at: "prompt" });
  await expect(heading(page, "Want to see it work?")).toBeVisible();
  await page.getByRole("button", { name: "Finish setup" }).click();
  await expect(welcome(page)).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "Want to see it work?")).toBeVisible();
  expect(await actions(page, "invites")).toEqual([]);
});

test("skipping agents leads through Invite to Welcome, and Back from Welcome walks the same path", async ({
  page,
}) => {
  await open(page, { at: "agents" });
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
  await page.getByRole("button", { name: "Skip", exact: true }).click();
  await expect(heading(page, "Who’s on your team?")).toBeVisible();
  await page.getByRole("button", { name: "Finish setup" }).click();
  await expect(welcome(page)).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "Who’s on your team?")).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
  expect(
    (await actions(page, "adjust")).map(({ agentsSkipped }) => agentsSkipped),
  ).toEqual([true, undefined, undefined, undefined]);
});

test("someone who joined from an invite goes from Connect agents to Welcome and never sees Invite", async ({
  page,
}) => {
  await open(page, { at: "agents", joinedProjectId: "acme-web" });
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
  await page.getByRole("button", { name: "Skip", exact: true }).click();
  await expect(welcome(page)).toBeVisible();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
  expect(await actions(page, "invites")).toEqual([]);
});

test("Open Thencee finishes onboarding once and records how setup went without names or paths", async ({
  page,
}) => {
  await open(page, { at: "welcome", agentsSkipped: false });
  await page.getByRole("button", { name: "Open Thencee" }).click();
  await expect
    .poll(async () => (await actions(page, "complete")).length)
    .toBe(1);
  await expect(welcome(page)).toHaveCount(0);
  await expect
    .poll(async () =>
      (await usage(page)).filter((event) =>
        event.startsWith("onboarding_finished"),
      ),
    )
    .toEqual(["onboarding_finished:team:scanned:a"]);
  const sent = (await usage(page)).join("\n");
  expect(sent).not.toContain("acme");
  expect(sent).toContain("onboarding_control_used:welcome:open_home:none");
});
