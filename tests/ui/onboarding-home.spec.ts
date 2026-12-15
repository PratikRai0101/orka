import { AxeBuilder } from "@axe-core/playwright";
import {
  drawnAt,
  onboardingCalls,
  onboardingCopied,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const checklist = (page: Page) =>
  page.getByRole("region", { name: "Finish setting up Thencee" });
const steps = (page: Page) => checklist(page).locator(".ob-home__step");
const step = (page: Page, title: string) =>
  steps(page).filter({ hasText: title });
const usage = async (page: Page) =>
  (await onboardingCalls(page, "record_desktop_usage")).flatMap(
    (args) => args.events as string[],
  );
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);

const firstRun = [
  "Run your first prompt",
  "Turn on background sync",
  "Invite a teammate",
  "Connect a GitHub repo",
  "Try a teammate’s skill",
  "Connect a second agent",
];

async function home(
  page: Page,
  options: SignedOutOptions["home"] = {},
  more: SignedOutOptions = {},
) {
  await page.clock.setFixedTime(drawnAt);
  await signedOut(page, {
    plugins: { claude: "installed", codex: "installed" },
    ...more,
    home: { ...options, draft: { backgroundAsked: true, ...options.draft } },
  });
  await expect(checklist(page)).toBeVisible();
}

test("first run lists the six steps with the one already done last, counts it, and has no accessibility violations", async ({
  page,
}) => {
  await home(page);
  await expect(steps(page).locator(".ob-home__title")).toHaveText(firstRun);
  await expect(checklist(page).locator(".ob-home__progress")).toHaveText(
    "1 of 6",
  );
  await expect(steps(page).locator(".ob-home__action")).toHaveText([
    "Copy",
    "Turn on",
    "Copy link",
    "Connect",
    "Invite",
    "View",
  ]);
  await expect(
    step(page, "Try a teammate’s skill").getByRole("button"),
  ).toBeDisabled();
  await expect(
    step(page, "Connect a second agent").getByRole("img"),
  ).toHaveAccessibleName("Done");
  await expect(
    page.getByRole("heading", { name: "Recent updates", exact: true }),
  ).toBeVisible();
  const first = (await checklist(page).boundingBox())!;
  const updates = (await page.locator(".home-updates").boundingBox())!;
  expect(updates.y).toBeGreaterThan(first.y + first.height);
  expect(
    (await new AxeBuilder({ page }).include(".project-home").analyze())
      .violations,
  ).toEqual([]);
});

test("at 1440 by 900 the checklist sits beside Recent updates", async ({
  page,
}) => {
  await page.setViewportSize({ width: 1440, height: 900 });
  await home(page);
  const list = (await checklist(page).boundingBox())!;
  const updates = (await page.locator(".home-updates").boundingBox())!;
  expect(list.width).toBe(400);
  expect(list.y).toBe(updates.y);
  expect(list.x).toBeGreaterThan(updates.x + updates.width);
});

test("nothing shared in setup adds Turn on sharing first, which opens the project’s sharing settings", async ({
  page,
}) => {
  await home(page, {
    sharing: { session: false, skill: false, memory: false, plan: false },
    draft: {
      share: {
        session: { on: false, to: "private" },
        skill: { on: false, to: "team" },
        memory: { on: false, to: "team" },
      },
    },
  });
  await expect(steps(page).locator(".ob-home__title")).toHaveText([
    "Turn on sharing",
    ...firstRun,
  ]);
  await expect(checklist(page).locator(".ob-home__progress")).toHaveText(
    "1 of 7",
  );
  await step(page, "Turn on sharing")
    .getByRole("button", { name: "Turn on" })
    .click();
  await expect(page.locator(".workspace-header h1")).toHaveText("Settings");
  await expect(page.getByText("Sharing", { exact: true })).toBeVisible();
});

test("each step is done by real data and sinks to the bottom, and Try a teammate’s skill opens once a teammate shares one", async ({
  page,
}) => {
  await home(
    page,
    {
      background: true,
      repository: true,
      teammates: ["maya"],
      skillFrom: "maya",
    },
    { activity: { read: true } },
  );
  await expect(checklist(page).locator(".ob-home__progress")).toHaveText(
    "5 of 6",
  );
  await expect(steps(page).locator(".ob-home__title")).toHaveText([
    "Try a teammate’s skill",
    "Run your first prompt",
    "Turn on background sync",
    "Invite a teammate",
    "Connect a GitHub repo",
    "Connect a second agent",
  ]);
  await expect(steps(page).locator(".ob-home__action")).toHaveText([
    "View",
    "View",
    "View",
    "View",
    "View",
    "View",
  ]);
  await step(page, "Try a teammate’s skill").getByRole("button").click();
  await expect(page.locator(".workspace-header h1")).toHaveText("Skills");
});

test("an invite already sent counts Invite a teammate as done", async ({
  page,
}) => {
  await home(page, {}, { team: { invited: ["maya@acme.com"] } });
  await expect(
    step(page, "Invite a teammate").getByRole("img"),
  ).toHaveAccessibleName("Done");
  await expect(checklist(page).locator(".ob-home__progress")).toHaveText(
    "2 of 6",
  );
});

test("Copy copies the first prompt and Copy link copies a fresh invite link", async ({
  page,
}) => {
  await home(page);
  await step(page, "Run your first prompt")
    .getByRole("button", { name: "Copy" })
    .click();
  await expect(
    step(page, "Run your first prompt").getByRole("button", { name: "Copied" }),
  ).toBeVisible();
  await step(page, "Invite a teammate")
    .getByRole("button", { name: "Copy link" })
    .click();
  await expect(
    step(page, "Invite a teammate").getByRole("button", { name: "Copied" }),
  ).toBeVisible();
  expect(await onboardingCopied(page)).toEqual([
    "Use Thencee to find what my teammates decided about auth, then follow it in this change.",
    "https://thencee.com/j/8fK2mQ4v9",
  ]);
  expect(
    (await onboardingCalls(page, "cloud_action")).map(({ action, input }) => [
      action,
      input,
    ]),
  ).toEqual([["invite", { projectId: "acme-web" }]]);
  await page.clock.runFor(2500);
  await expect(
    step(page, "Run your first prompt").getByRole("button", { name: "Copy" }),
  ).toBeVisible();
});

test("a refused copy says so in a toast at the bottom of Home", async ({
  page,
}) => {
  await home(page, {}, { clipboard: false });
  await step(page, "Run your first prompt")
    .getByRole("button", { name: "Copy" })
    .click();
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t copy the prompt.",
  );
});

test("Connect on a GitHub repo opens the repository setup, and Connect on a second agent opens Connections", async ({
  page,
}) => {
  await home(page, {}, { plugins: { claude: "installed" } });
  await expect(
    step(page, "Connect a second agent").getByRole("button"),
  ).toHaveText("Connect");
  await step(page, "Connect a GitHub repo")
    .getByRole("button", { name: "Connect" })
    .click();
  await expect(page.getByRole("dialog")).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(page.getByRole("dialog")).toHaveCount(0);
  await step(page, "Connect a second agent")
    .getByRole("button", { name: "Connect" })
    .click();
  await expect(page.locator(".workspace-header h1")).toHaveText("Settings");
  await expect(
    page.getByRole("heading", { name: "Connections", level: 2 }),
  ).toBeVisible();
});

test("a server that can’t link GitHub repositories leaves that step out", async ({
  page,
}) => {
  await home(page);
  await page.evaluate(() => {
    const control = (
      window as unknown as {
        __TAURI_INTERNALS__: {
          invoke: (
            command: string,
            args: Record<string, unknown>,
          ) => Promise<unknown>;
        };
      }
    ).__TAURI_INTERNALS__;
    const invoke = control.invoke;
    control.invoke = async (command, args) =>
      command === "repository_command" && args.action === "capabilities"
        ? { enabled: false }
        : invoke(command, args);
  });
  await page.getByRole("button", { name: /^View Skills/ }).click();
  await page.getByRole("button", { name: "Home", exact: true }).click();
  await expect(steps(page).locator(".ob-home__title")).toHaveText(
    firstRun.filter((title) => title !== "Connect a GitHub repo"),
  );
});

test("the step buttons record what was pressed without names, emails or links", async ({
  page,
}) => {
  await home(page);
  await step(page, "Run your first prompt")
    .getByRole("button", { name: "Copy" })
    .click();
  await step(page, "Invite a teammate")
    .getByRole("button", { name: "Copy link" })
    .click();
  await step(page, "Connect a second agent")
    .getByRole("button", { name: "View" })
    .click();
  await expect
    .poll(async () =>
      (await usage(page)).filter((event) =>
        event.startsWith("onboarding_control_used:home"),
      ),
    )
    .toEqual([
      "onboarding_control_used:home:prompt_copy:first",
      "onboarding_control_used:home:invite_copy_link:none",
      "onboarding_control_used:home:view:none",
    ]);
  const sent = (await usage(page)).join("\n");
  for (const secret of ["acme", "maya", "thencee.com", "8fK2mQ4v9"])
    expect(sent).not.toContain(secret);
});

test("while the first sync runs Home’s header shows Syncing, and a problem shows Needs attention that opens the sync panel", async ({
  page,
}) => {
  await home(page, { draft: { step: "syncing" } });
  await expect(page.locator(".workspace-header .ob-state")).toHaveText(
    "Syncing",
  );
  await page.close();
});

test("a sync problem shows Needs attention in Home’s header, which opens the sync panel", async ({
  page,
}) => {
  await home(page, { draft: { step: "sync-error" } });
  const pill = page.getByRole("button", { name: "Needs attention" });
  await expect(pill).toBeVisible();
  await pill.click();
  await expect(
    page.getByRole("dialog", { name: "Sync status and notifications" }),
  ).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(pill).toBeFocused();
  expect(
    (await new AxeBuilder({ page }).include(".workspace-header").analyze())
      .violations,
  ).toEqual([]);
});

test("once the first sync is done the header goes back to its usual status", async ({
  page,
}) => {
  await home(page);
  await expect(page.locator(".workspace-header .ob-state")).toHaveCount(0);
  await expect(page.locator(".workspace-header .sync-status")).toBeVisible();
  expect(await actions(page, "adjust")).toEqual([]);
});
