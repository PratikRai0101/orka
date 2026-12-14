import { AxeBuilder } from "@axe-core/playwright";
import {
  history,
  onboardingCalls,
  openLink,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const token = "8f2c".repeat(12);
const link = `orka://join/${token}`;
const available = {
  status: "available",
  projectName: "acme-web",
  expiresAt: "2026-12-16T12:00:00Z",
  invitedBy: "Maya",
  teammates: 4,
};
const join = (page: Page) =>
  page.getByRole("dialog", { name: "Join acme-web?" });
const expired = (page: Page) =>
  page.getByRole("dialog", { name: "This invite has expired" });
const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, level: 1 });
const usage = async (page: Page) =>
  (await onboardingCalls(page, "record_desktop_usage")).flatMap(
    (args) => args.events as string[],
  );
const violations = async (page: Page) =>
  (
    await new AxeBuilder({ page }).include('[role="dialog"]').analyze()
  ).violations.map(({ id }) => id);
const folder = (name: string) =>
  history.find((project) => project.name === name)!.path;

const steps: {
  name: string;
  title: string;
  options: SignedOutOptions;
}[] = [
  {
    name: "Profile",
    title: "Who are you?",
    options: { step: "profile" },
  },
  {
    name: "Pick a project",
    title: "Which projects do you want to add?",
    options: {
      step: "select",
      draft: {
        reviewed: true,
        projects: history,
        selected: [folder("acme-web")],
      },
    },
  },
  {
    name: "Select what to share",
    title: "What should your team see?",
    options: {
      step: "sharing",
      draft: {
        setup: "team",
        projects: history,
        selected: [folder("acme-web")],
      },
    },
  },
];

for (const { name, title, options } of steps)
  test(`an invite link opened on ${name} shows the join dialog over it without accessibility violations`, async ({
    page,
  }) => {
    await signedOut(page, { ...options, preview: available });
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
    await openLink(page, link);
    await expect(join(page)).toBeVisible();
    await expect(join(page)).toContainText("Maya invited you · 4 teammates.");
    await expect(join(page)).toContainText(
      "Joining takes you to Connect agents.",
    );
    await expect(
      join(page).getByRole("button", { name: "Join acme-web" }),
    ).toBeVisible();
    expect(await violations(page)).toEqual([]);
    await join(page).getByRole("button", { name: "Cancel" }).click();
    await expect(join(page)).toHaveCount(0);
    await expect(page.getByRole("heading", { name: title })).toBeVisible();
  });

test("Cancel keeps a typed name, and focus goes back to where it was", async ({
  page,
}) => {
  await signedOut(page, { step: "profile", preview: available });
  const field = page.getByRole("textbox", { name: "Name" });
  await field.fill("Alex Rivera");
  await field.focus();
  await openLink(page, link);
  await expect(join(page)).toBeVisible();
  await page.keyboard.press("Escape");
  await expect(join(page)).toHaveCount(0);
  await expect(field).toHaveValue("Alex Rivera");
  await expect(field).toBeFocused();
});

test("Cancel keeps the projects chosen", async ({ page }) => {
  await signedOut(page, { ...steps[1].options, preview: available });
  await page.getByRole("checkbox", { name: /design-system/ }).check();
  await openLink(page, link);
  await join(page).getByRole("button", { name: "Cancel" }).click();
  await expect(join(page)).toHaveCount(0);
  await expect(page.getByRole("checkbox", { name: /acme-web/ })).toBeChecked();
  await expect(
    page.getByRole("checkbox", { name: /design-system/ }),
  ).toBeChecked();
  expect(
    (await onboardingCalls(page, "cloud_action")).map(({ action }) => action),
  ).toEqual([]);
});

test("Join takes the person straight to Connect agents", async ({ page }) => {
  await signedOut(page, { ...steps[1].options, preview: available });
  await openLink(page, link);
  await join(page).getByRole("button", { name: "Join acme-web" }).click();
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
  await expect(join(page)).toHaveCount(0);
  const joined = await onboardingCalls(page, "cloud_action");
  expect(joined.map(({ action, input }) => [action, input])).toEqual([
    [
      "join",
      {
        token,
        serviceUrl: "https://api.tryorca.ai",
        sharing: expect.any(Object),
      },
    ],
  ]);
  const checkpoints = (await onboardingCalls(page, "onboarding_command"))
    .filter(({ action }) => action === "checkpoint")
    .map(({ input }) => input);
  expect(checkpoints).toEqual([
    expect.objectContaining({
      step: "ready",
      at: "agents",
      joinedProjectId: "acme-web",
    }),
  ]);
});

test("while joining the main button says Joining, and Cancel stops waiting", async ({
  page,
}) => {
  await signedOut(page, {
    ...steps[1].options,
    preview: available,
    join: "pending",
  });
  await openLink(page, link);
  await join(page).getByRole("button", { name: "Join acme-web" }).click();
  const joining = join(page).getByRole("button", { name: "Joining" });
  await expect(joining).toBeDisabled();
  expect(await violations(page)).toEqual([]);
  await join(page).getByRole("button", { name: "Cancel" }).click();
  await expect(join(page)).toHaveCount(0);
  expect(await onboardingCalls(page, "cancel_project_setup")).toHaveLength(1);
  await expect(
    heading(page, "Which projects do you want to add?"),
  ).toBeVisible();
});

test("an expired invite says so, names who to ask, and goes back to setup", async ({
  page,
}) => {
  await signedOut(page, {
    ...steps[1].options,
    preview: { status: "unavailable", invitedBy: "Maya" },
  });
  await openLink(page, link);
  await expect(expired(page)).toBeVisible();
  await expect(expired(page)).toContainText("Ask Maya for a new link.");
  const back = expired(page).getByRole("button", { name: "Back to setup" });
  await expect(back).toBeFocused();
  await expect(
    expired(page).getByRole("button", { name: /Cancel|Join/ }),
  ).toHaveCount(0);
  expect(await violations(page)).toEqual([]);
  await back.click();
  await expect(expired(page)).toHaveCount(0);
  await expect(
    heading(page, "Which projects do you want to add?"),
  ).toBeVisible();
  await expect(page.getByRole("checkbox", { name: /acme-web/ })).toBeChecked();
});

test("a join that fails because the invite ran out shows the expired dialog; any other failure offers Try again", async ({
  page,
}) => {
  await signedOut(page, {
    ...steps[1].options,
    preview: available,
    join: "fail",
  });
  await openLink(page, link);
  await join(page).getByRole("button", { name: "Join acme-web" }).click();
  await expect(join(page).getByRole("alert")).toContainText(
    "Couldn’t join acme-web.",
  );
  await setOnboarding(page, { preview: { status: "unavailable" } });
  await join(page).getByRole("button", { name: "Try again" }).click();
  await expect(expired(page)).toBeVisible();
  await expect(expired(page)).toContainText(
    "Ask your teammate for a new link.",
  );
});

test("Try again after a failed join can still succeed", async ({ page }) => {
  await signedOut(page, {
    ...steps[1].options,
    preview: available,
    join: "fail",
  });
  await openLink(page, link);
  await join(page).getByRole("button", { name: "Join acme-web" }).click();
  await expect(join(page).getByRole("alert")).toContainText(
    "Couldn’t join acme-web.",
  );
  await setOnboarding(page, { join: undefined });
  await join(page).getByRole("button", { name: "Try again" }).click();
  await expect(
    heading(page, "Which agents should use your library?"),
  ).toBeVisible();
});

test("the join dialog records its buttons without the project or the link", async ({
  page,
}) => {
  await signedOut(page, { ...steps[1].options, preview: available });
  await openLink(page, link);
  await join(page).getByRole("button", { name: "Cancel" }).click();
  await expect
    .poll(async () =>
      (await usage(page)).filter((event) => event.includes(":join")),
    )
    .toEqual([
      "onboarding_step_shown:join",
      "onboarding_control_used:join:join_cancel:none",
      "onboarding_step_skipped:join:under_10s",
    ]);
  const sent = (await usage(page)).join("\n");
  expect(sent).not.toContain("acme");
  expect(sent).not.toContain(token);
});

test("an invite link opened before sign-in is offered once signed in", async ({
  page,
}) => {
  await signedOut(page, { inviteLink: link, preview: available });
  await page.getByRole("textbox", { name: "Email" }).fill("alex@acme.com");
  await page.getByRole("button", { name: "Continue with email" }).click();
  await expect(heading(page, "Check your inbox")).toBeVisible();
  await page.keyboard.type("123456");
  await expect(join(page)).toBeVisible();
  await join(page).getByRole("button", { name: "Cancel" }).click();
  await expect(
    page.getByRole("heading", { name: "Who are you?" }),
  ).toBeVisible();
});
