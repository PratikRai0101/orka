import { AxeBuilder } from "@axe-core/playwright";
import {
  history,
  onboardingCalls,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const web = history.find(({ name }) => name === "acme-web")!;
const title = "Which agents should use your library?";
const pill = (page: Page) => page.locator(".ob-shell__status [role=status]");
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const row = (page: Page, name: string, tag?: string) =>
  page
    .getByRole("listitem")
    .filter({ hasText: name })
    .filter(tag ? { hasText: tag } : {})
    .first();

async function open(
  page: Page,
  step: SignedOutOptions["step"] = "syncing",
  options: SignedOutOptions = {},
) {
  await signedOut(page, {
    step,
    ...options,
    draft: {
      setup: "team",
      at: "agents",
      reviewed: true,
      projects: history,
      selected: [web.path],
      ...options.draft,
    },
  });
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
}

test("setting sharing starts sync and goes straight to the agents, with no sync screen", async ({
  page,
}) => {
  await signedOut(page, {
    step: "sharing",
    draft: { setup: "team", projects: history, selected: [web.path] },
  });
  await page
    .getByRole("button", { name: "Connect agents", exact: true })
    .click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await expect(pill(page)).toHaveText("Syncing");
  await expect(page.getByRole("progressbar")).toHaveCount(0);
  expect(await actions(page, "batch-sync")).toEqual([{ retry: false }]);
  const saved = (await actions(page, "checkpoint")).at(-1);
  expect(saved).toMatchObject({ step: "syncing", at: "agents" });
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
});

test("the pill turns green when sync finishes, then hides, and is not a control", async ({
  page,
}) => {
  await open(page);
  await expect(pill(page)).toHaveText("Syncing");
  await expect(page.getByRole("button", { name: /Syncing/ })).toHaveCount(0);
  await pill(page).click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await setOnboarding(page, { job: { step: "ready" } });
  await expect(pill(page)).toHaveText("Synced");
  await expect(pill(page)).toHaveCount(0, { timeout: 8000 });
});

test("a finished sync shows no pill when the screen is opened later", async ({
  page,
}) => {
  await open(page, "ready");
  await expect(page.getByRole("button", { name: "Skip" })).toBeVisible();
  await expect(pill(page)).toHaveCount(0);
});

test("offline shows on the pill and sync starts again when the network is back", async ({
  page,
}) => {
  await open(page, "offline");
  await expect(pill(page)).toHaveText("Offline");
  await setOnboarding(page, { sync: { step: "syncing" } });
  await page.evaluate(() => window.dispatchEvent(new Event("online")));
  await expect(pill(page)).toHaveText("Syncing");
  expect(await actions(page, "batch-sync")).toEqual([{ retry: true }]);
});

test("a sync problem shows on the pill and disables nothing", async ({
  page,
}) => {
  await open(page, "sync-error", { plugins: { claude: "up_to_date" } });
  await expect(pill(page)).toHaveText("Needs attention");
  await expect(row(page, "Claude Code", "Local")).toContainText("Connected");
  await expect(
    page.getByRole("button", { name: "Try a prompt" }),
  ).toBeEnabled();
  await expect(page.getByRole("button", { name: "Skip" })).toBeEnabled();
  await expect(
    page.getByRole("button", { name: "Connect Codex (local)" }),
  ).toBeEnabled();
});

test("a project that finished with a problem needs attention", async ({
  page,
}) => {
  await open(page, "syncing", {
    draft: {
      projects: history.map((project) =>
        project.path === web.path
          ? { ...project, status: "error", error: "problem" }
          : project,
      ),
    },
  });
  await setOnboarding(page, { job: { step: "ready" } });
  await expect(pill(page)).toHaveText("Needs attention");
});

test("sharing can still be changed after sync started, without starting it again", async ({
  page,
}) => {
  await open(page);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "What should your team see?" }),
  ).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Back", exact: true }),
  ).toBeDisabled();
  await page.getByRole("switch", { name: "Share sessions" }).click();
  await expect(
    page.getByRole("switch", { name: "Share sessions" }),
  ).not.toBeChecked();
  await expect
    .poll(async () => (await actions(page, "adjust")).at(-1))
    .toMatchObject({ share: { session: { on: false } } });
  await page
    .getByRole("button", { name: "Connect agents", exact: true })
    .click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  expect(await actions(page, "batch-sync")).toEqual([]);
  expect(await actions(page, "checkpoint")).toEqual([]);
});

test("a local agent connects in one click and enables the main button", async ({
  page,
}) => {
  await open(page);
  const next = page.getByRole("button", { name: "Try a prompt" });
  await expect(next).toBeDisabled();
  await page
    .getByRole("button", { name: "Connect Claude Code (local)" })
    .click();
  await expect(row(page, "Claude Code", "Local")).toContainText("Connected");
  await expect(next).toBeEnabled();
  expect(await onboardingCalls(page, "install_orka_plugin")).toEqual([
    { host: "claude" },
  ]);
  await expect(page.getByText("Waiting for browser")).toHaveCount(0);
});

test("a failed connection names the agent and offers Retry on that row", async ({
  page,
}) => {
  await open(page, "syncing", { install: { codex: "not_found" } });
  await page.getByRole("button", { name: "Connect Codex (local)" }).click();
  await expect(page.getByText("Couldn’t connect Codex.")).toBeVisible();
  const retry = page.getByRole("button", { name: "Retry Codex (local)" });
  await expect(retry).toBeVisible();
  await expect(
    page.getByRole("button", { name: "Connect Claude Code (local)" }),
  ).toBeEnabled();
  await setOnboarding(page, { install: { codex: "installed" } });
  await retry.click();
  await expect(row(page, "Codex", "Local")).toContainText("Connected");
});

test("hosted rows are dimmed on a server without hosted connections", async ({
  page,
}) => {
  await open(page, "syncing", { hosted: { offered: [] } });
  for (const name of ["Codex", "Claude Code"]) {
    await expect(row(page, name, "Hosted")).toContainText("Not on this server");
    await expect(row(page, name, "Hosted").getByRole("button")).toHaveCount(0);
  }
});

test("every agent can be reached by scrolling the list", async ({ page }) => {
  await open(page);
  const last = page.getByRole("button", { name: "Set up Zed" });
  await last.scrollIntoViewIfNeeded();
  await expect(last).toBeInViewport();
  await expect(page.locator(".ob-agents__list > li")).toHaveCount(11);
});

test("skip leaves the agents without connecting any", async ({ page }) => {
  await open(page);
  await page.getByRole("button", { name: "Skip" }).click();
  await expect(page.getByRole("heading", { name: title })).toHaveCount(0);
  expect((await actions(page, "adjust")).at(-1)).toEqual({
    agentsSkipped: true,
    at: "invite",
  });
  expect(await onboardingCalls(page, "install_orka_plugin")).toEqual([]);
});

test("back from the next step returns to the agents without overwriting the running sync", async ({
  page,
}) => {
  await open(page);
  await page.getByRole("button", { name: "Skip" }).click();
  await expect(page.getByRole("heading", { name: title })).toHaveCount(0);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByRole("heading", { name: title })).toBeVisible();
  await expect(pill(page)).toHaveText("Syncing");
  expect(await actions(page, "checkpoint")).toEqual([]);
  expect((await actions(page, "adjust")).at(-1)).toEqual({ at: "agents" });
});
