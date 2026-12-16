import { AxeBuilder } from "@axe-core/playwright";
import {
  history,
  onboardingCalls,
  onboardingCopied,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const web = history.find(({ name }) => name === "acme-web")!;
const agentsTitle = "Which agents should use your library?";
const promptTitle = "Want to see it work?";
const address = "https://mcp.example.test/mcp";
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const row = (page: Page, name: string, tag?: string) =>
  page
    .locator(".ob-agents__list > li")
    .filter({ hasText: name })
    .filter(tag ? { hasText: tag } : {})
    .first();
const status = (page: Page) =>
  page.locator(".ob-prompts > header [role=status]");
const prompts = (page: Page) => page.locator(".ob-prompts__list > li");
const main = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });

async function open(
  page: Page,
  at: "agents" | "prompt",
  options: SignedOutOptions = {},
) {
  await signedOut(page, {
    step: "syncing",
    ...options,
    draft: {
      setup: "team",
      at,
      reviewed: true,
      projects: history,
      selected: [web.path],
      ...options.draft,
    },
  });
  await expect(
    page.getByRole("heading", {
      name: at === "agents" ? agentsTitle : promptTitle,
    }),
  ).toBeVisible();
}

test("a hosted agent opens the browser, waits, and turns green when the connection arrives", async ({
  page,
}) => {
  await open(page, "agents");
  await expect(main(page, "Try a prompt")).toBeDisabled();
  await page.getByRole("button", { name: "Connect Codex (hosted)" }).click();
  await expect(row(page, "Codex", "Hosted")).toContainText(
    "Waiting for browser",
  );
  expect(await onboardingCalls(page, "open_web_link")).toEqual([
    { url: "https://chatgpt.com/#settings/Connectors" },
  ]);
  expect(await onboardingCopied(page)).toEqual([address]);
  await expect(page.getByRole("alert")).toContainText("Server address copied.");
  await expect(
    page.getByRole("button", { name: "Connect Claude Code (hosted)" }),
  ).toBeEnabled();
  await expect(main(page, "Try a prompt")).toBeDisabled();
  await setOnboarding(page, { hosted: { connected: ["codex"] } });
  await expect(row(page, "Codex", "Hosted")).toContainText("Connected");
  await expect(main(page, "Try a prompt")).toBeEnabled();
});

test("coming back from the browser without connecting returns the row to Connect", async ({
  page,
}) => {
  await page.clock.install();
  await open(page, "agents");
  await page
    .getByRole("button", { name: "Connect Claude Code (hosted)" })
    .click();
  await expect(row(page, "Claude Code", "Hosted")).toContainText(
    "Waiting for browser",
  );
  expect(await onboardingCalls(page, "open_web_link")).toEqual([
    { url: "https://claude.ai/customize/connectors" },
  ]);
  await page.clock.fastForward(30_000);
  await expect(row(page, "Claude Code", "Hosted")).toContainText(
    "Waiting for browser",
  );
  await page.evaluate(() => window.dispatchEvent(new Event("focus")));
  await page.clock.fastForward(15_000);
  await expect(
    page.getByRole("button", { name: "Connect Claude Code (hosted)" }),
  ).toBeVisible();
  await expect(page.getByText(/Couldn’t connect/)).toHaveCount(0);
});

test("a browser that will not open is a failed connection with Retry", async ({
  page,
}) => {
  await open(page, "agents", { browser: false });
  await page.getByRole("button", { name: "Connect Codex (hosted)" }).click();
  await expect(page.getByText("Couldn’t connect Codex.")).toBeVisible();
  await expect(page.getByText(/Server address copied/)).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Retry Codex (hosted)" }),
  ).toBeVisible();
});

test("Set up copies a prompt for that agent with the server address and enables the main button", async ({
  page,
}) => {
  await open(page, "agents");
  await page.getByRole("button", { name: "Set up Cursor" }).click();
  await expect(row(page, "Cursor")).toContainText("Prompt copied");
  await expect(
    page.getByRole("button", { name: "Set up GitHub Copilot" }),
  ).toBeVisible();
  const [copied] = await onboardingCopied(page);
  expect(copied).toContain("Set up Thencee in Cursor.");
  expect(copied).toContain(address);
  expect(copied).toContain("~/.cursor/mcp.json");
  await expect(main(page, "Try a prompt")).toBeEnabled();
  for (const name of [
    "GitHub Copilot",
    "Gemini CLI",
    "Windsurf",
    "Cline",
    "OpenCode",
    "Zed",
  ]) {
    await page.getByRole("button", { name: `Set up ${name}` }).click();
    await expect(row(page, name)).toContainText("Prompt copied");
    const text = (await onboardingCopied(page)).at(-1)!;
    expect(text).toContain(`Set up Thencee in ${name}.`);
    expect(text).toContain(address);
    expect(text).not.toContain("your MCP settings");
  }
});

test("a setup prompt that cannot be copied says so and leaves the row as it was", async ({
  page,
}) => {
  await open(page, "agents", { clipboard: false });
  await page.getByRole("button", { name: "Set up Zed" }).click();
  await expect(page.getByText("Couldn’t copy the setup prompt.")).toBeVisible();
  await expect(page.getByRole("button", { name: "Set up Zed" })).toBeVisible();
});

test("a server with no hosted address offers only the local agents", async ({
  page,
}) => {
  await open(page, "agents", { hosted: { address: null, offered: [] } });
  await expect(page.getByText("Not on this server")).toHaveCount(9);
  await expect(page.getByRole("button", { name: /^Set up/ })).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Connect Claude Code (local)" }),
  ).toBeEnabled();
});

test("a server that takes other agents but not Claude or Codex still offers Set up", async ({
  page,
}) => {
  await open(page, "agents", { hosted: { offered: [] } });
  await expect(page.getByText("Not on this server")).toHaveCount(2);
  await expect(page.getByRole("button", { name: /^Set up/ })).toHaveCount(7);
});

test("Try a prompt opens the prompt step and Back returns to the agents", async ({
  page,
}) => {
  await open(page, "agents", { plugins: { claude: "installed" } });
  await main(page, "Try a prompt").click();
  await expect(page.getByRole("heading", { name: promptTitle })).toBeVisible();
  expect((await actions(page, "adjust")).at(-1)).toEqual({
    agentsSkipped: false,
    at: "prompt",
  });
  await expect(page.locator(".ob-shell__status [role=status]")).toHaveCount(0);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(page.getByRole("heading", { name: agentsTitle })).toBeVisible();
  expect((await actions(page, "checkpoint")).length).toBe(0);
});

test("Skip on the agents passes the prompt step", async ({ page }) => {
  await open(page, "agents");
  await page.getByRole("button", { name: "Skip", exact: true }).click();
  await expect(page.getByRole("heading", { name: agentsTitle })).toHaveCount(0);
  await expect(page.getByRole("heading", { name: promptTitle })).toHaveCount(0);
  expect((await actions(page, "adjust")).at(-1)).toEqual({
    agentsSkipped: true,
    at: "invite",
  });
});

test("Copy puts the exact prompt on the clipboard and marks that row for a moment", async ({
  page,
}) => {
  await page.clock.install();
  await open(page, "prompt");
  await expect(prompts(page)).toHaveCount(3);
  await page.getByRole("button", { name: "Copy prompt 2" }).click();
  expect(await onboardingCopied(page)).toEqual([
    "Use Thencee to run our team’s review skill on my diff.",
  ]);
  await expect(prompts(page).nth(1)).toContainText("Copied");
  await expect(page.getByRole("button", { name: /^Copy prompt/ })).toHaveCount(
    2,
  );
  await expect(status(page)).toHaveText("Waiting for your agent");
  await page.clock.fastForward(2_500);
  await expect(page.getByRole("button", { name: /^Copy prompt/ })).toHaveCount(
    3,
  );
  expect(
    (await new AxeBuilder({ page }).analyze()).violations.map(({ id }) => id),
  ).toEqual([]);
});

test("the pill waits for a read, and a call that reads nothing is not enough", async ({
  page,
}) => {
  await open(page, "prompt");
  await expect(status(page)).toHaveText("Waiting for your agent");
  await expect(main(page, "Invite team")).toBeEnabled();
  await setOnboarding(page, { activity: { call: true } });
  await page.waitForTimeout(3_500);
  await expect(status(page)).toHaveText("Waiting for your agent");
  await setOnboarding(page, { activity: { call: true, read: true } });
  await expect(status(page)).toHaveText("Agent connected");
  await expect(page.getByRole("button", { name: "Do this later" })).toHaveCount(
    0,
  );
});

test("after a minute with no call the pill says so and offers to do it later", async ({
  page,
}) => {
  await page.clock.install();
  await open(page, "prompt");
  await page.clock.fastForward(50_000);
  await expect(status(page)).toHaveText("Waiting for your agent");
  await expect(page.getByRole("button", { name: "Do this later" })).toHaveCount(
    0,
  );
  await page.clock.fastForward(15_000);
  await expect(status(page)).toHaveText("No call yet");
  await expect(main(page, "Invite team")).toBeEnabled();
  await setOnboarding(page, { activity: { call: true, read: true } });
  await page.clock.fastForward(4_000);
  await expect(status(page)).toHaveText("Agent connected");
});

test("Do this later moves on without a call", async ({ page }) => {
  await page.clock.install();
  await open(page, "prompt");
  await page.clock.fastForward(65_000);
  await page.getByRole("button", { name: "Do this later" }).click();
  await expect(page.getByRole("heading", { name: promptTitle })).toHaveCount(0);
  expect((await actions(page, "adjust")).at(-1)).toEqual({ at: "invite" });
});

test("an expired hosted sign-in with no other agent shows on the pill", async ({
  page,
}) => {
  await open(page, "prompt", { hosted: { expired: ["claude"] } });
  await expect(status(page)).toHaveText("Agent sign-in expired");
  await expect(main(page, "Invite team")).toBeEnabled();
});

test("an expired hosted sign-in does not show while a local agent is connected", async ({
  page,
}) => {
  await open(page, "prompt", {
    hosted: { expired: ["claude"] },
    plugins: { codex: "installed" },
  });
  await expect(status(page)).toHaveText("Waiting for your agent");
});

test("Just for me reads “I” and “my” and finishes setup", async ({ page }) => {
  await open(page, "prompt", { draft: { setup: "solo" } });
  await expect(prompts(page)).toHaveCount(3);
  await expect(prompts(page).first()).toContainText(
    "what I decided about auth",
  );
  await expect(page.locator(".ob-prompts")).not.toContainText(/teammates|team/);
  await expect(main(page, "Finish setup")).toBeEnabled();
  await expect(main(page, "Invite team")).toHaveCount(0);
});

test("a project made in onboarding asks the agent to save, and only a save counts", async ({
  page,
}) => {
  const made = { ...web, created: true };
  await open(page, "prompt", {
    draft: { projects: [made], selected: [made.path] },
  });
  for (const line of await prompts(page).allTextContents())
    expect(line).toMatch(/save|turn what we just did into a skill/);
  await expect(page.locator(".ob-prompts")).not.toContainText(/find|read/);
  await setOnboarding(page, { activity: { call: true, read: true } });
  await page.waitForTimeout(3_500);
  await expect(status(page)).toHaveText("Waiting for your agent");
  await setOnboarding(page, { activity: { call: true, write: true } });
  await expect(status(page)).toHaveText("Saved to your library");
});

test("with every type off there are two connection prompts and any call counts", async ({
  page,
}) => {
  const off = { on: false, to: "team" };
  await open(page, "prompt", {
    draft: { share: { session: off, skill: off, memory: off } },
  });
  await expect(prompts(page)).toHaveCount(2);
  await expect(prompts(page).first()).toContainText(
    "list the projects I’m connected to",
  );
  await setOnboarding(page, { activity: { call: true } });
  await expect(status(page)).toHaveText("Agent connected");
});

test("joining from an invite lands on the agents and ends in the joined project", async ({
  page,
}) => {
  await open(page, "agents", {
    draft: { setup: undefined, joinedProjectId: "team-project", selected: [] },
    plugins: { claude: "installed" },
  });
  await expect(
    page.getByRole("button", { name: "Back", exact: true }),
  ).toBeDisabled();
  await main(page, "Try a prompt").click();
  await expect(prompts(page).first()).toContainText("teammates");
  await main(page, "Finish setup").click();
  await page.getByRole("button", { name: "Open Thencee" }).click();
  await expect
    .poll(async () => (await actions(page, "complete")).at(-1))
    .toEqual({});
});
