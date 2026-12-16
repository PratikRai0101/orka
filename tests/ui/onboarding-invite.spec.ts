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

const names = ["acme-web", "design-system", "mobile-app"];
const chosen = history
  .filter(({ name }) => names.includes(name))
  .map((project) => ({ ...project, projectId: project.name }));
const all = chosen.map(({ projectId }) => projectId);
const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
const emails = (page: Page) => page.getByRole("textbox", { name: "Emails" });
const pills = (page: Page) => page.locator(".ob-invite__chip");
const invited = (page: Page) => page.locator(".ob-invited__email");
const send = (page: Page, name = "Send invite") =>
  page.getByRole("button", { name, exact: true });
const selector = (page: Page, name = "all projects") =>
  page.getByRole("button", { name: `Invite to ${name}` });

const violations = async (page: Page) =>
  (
    await new AxeBuilder({ page }).exclude(".ob-invite__placeholder").analyze()
  ).violations.map(({ id }) => id);

async function open(page: Page, options: SignedOutOptions = {}) {
  await signedOut(page, {
    step: "syncing",
    ...options,
    draft: {
      setup: "team",
      at: "invite",
      reviewed: true,
      projects: chosen,
      selected: chosen.map(({ path }) => path),
      ...options.draft,
    },
  });
  await expect(
    page.getByRole("heading", { name: "Who’s on your team?" }),
  ).toBeVisible();
}

test("typing works straight away, a comma makes a pill, and one press sends every email to all the projects", async ({
  page,
}) => {
  await open(page, { team: { invited: ["kai@acme.com"] } });
  await expect(emails(page)).toBeFocused();
  await expect(page.getByText("Add emails, separated by commas")).toBeVisible();
  await expect(send(page)).toBeDisabled();
  await page.keyboard.type("maya@acme");
  await expect(pills(page)).toHaveCount(0);
  await expect(send(page)).toBeDisabled();
  await page.keyboard.type(".com,");
  await expect(pills(page)).toHaveText(["maya@acme.com"]);
  await expect(emails(page)).toHaveValue("");
  await expect(send(page)).toBeEnabled();
  expect(await violations(page)).toEqual([]);
  await page.keyboard.type("sam@acme.com, lee@acme.com,");
  await expect(pills(page)).toHaveCount(3);
  await send(page, "Send 3 invites").click();
  await expect(pills(page)).toHaveCount(0);
  await expect(invited(page)).toHaveText([
    "maya@acme.com",
    "sam@acme.com",
    "lee@acme.com",
    "kai@acme.com",
  ]);
  expect(await actions(page, "invite-send")).toEqual([
    {
      emails: ["maya@acme.com", "sam@acme.com", "lee@acme.com"],
      projectIds: all,
    },
  ]);
  await expect(send(page)).toBeDisabled();
});

test("pasting several emails makes pills, Backspace removes the last and Enter sends", async ({
  page,
}) => {
  await open(page);
  await emails(page).evaluate((node) => {
    const data = new DataTransfer();
    data.setData(
      "text",
      "maya@acme.com; sam@acme.com\nlee@acme.com maya@acme.com",
    );
    node.dispatchEvent(
      new ClipboardEvent("paste", {
        clipboardData: data,
        bubbles: true,
        cancelable: true,
      }),
    );
  });
  await expect(pills(page)).toHaveText([
    "maya@acme.com",
    "sam@acme.com",
    "lee@acme.com",
  ]);
  await page.keyboard.press("Backspace");
  await page.getByRole("button", { name: "Remove maya@acme.com" }).click();
  await expect(pills(page)).toHaveText(["sam@acme.com"]);
  await expect(emails(page)).toBeFocused();
  await page.keyboard.type("lee@acme.com");
  await page.keyboard.press("Enter");
  await expect(pills(page)).toHaveCount(2);
  await page.keyboard.press("Enter");
  await expect(invited(page)).toHaveText(["sam@acme.com", "lee@acme.com"]);
});

test("a bad email turns red, names itself in a toast that stays, and blocks sending until it is removed", async ({
  page,
}) => {
  await page.clock.install();
  await open(page);
  await emails(page).fill("maya@acme.com, sam@acme,");
  const bad = pills(page).filter({ hasText: "sam@acme" });
  await expect(bad).toHaveAttribute("data-problem", "invalid");
  await expect(pills(page).first()).not.toHaveAttribute("data-problem");
  const toast = page.getByRole("alert");
  await expect(toast).toHaveText("sam@acme isn’t a full email address.");
  await expect(send(page)).toBeDisabled();
  await page.clock.fastForward(30_000);
  await expect(toast).toBeVisible();
  await page.getByRole("button", { name: "Remove sam@acme" }).click();
  await expect(toast).toHaveCount(0);
  await expect(send(page)).toBeEnabled();
  expect(await actions(page, "invite-send")).toEqual([]);
});

test("an email already invited to the chosen projects turns red, and is fine for a project it is not in", async ({
  page,
}) => {
  await open(page, {
    team: {
      invited: [{ email: "maya@acme.com", projectIds: ["design-system"] }],
    },
  });
  await emails(page).fill("Maya@acme.com, lee@acme.com,");
  await expect(pills(page).first()).toHaveAttribute("data-problem", "invited");
  await expect(page.getByRole("alert")).toHaveText(
    "Maya@acme.com is already invited.",
  );
  await expect(send(page)).toBeDisabled();
  await selector(page).click();
  await page.getByRole("menuitemradio", { name: "acme-web" }).click();
  await expect(pills(page).first()).not.toHaveAttribute("data-problem");
  await expect(page.getByRole("alert")).toHaveCount(0);
  await send(page, "Send 2 invites").click();
  await expect(invited(page)).toHaveText(["Maya@acme.com", "lee@acme.com"]);
  expect(await actions(page, "invite-send")).toEqual([
    { emails: ["Maya@acme.com", "lee@acme.com"], projectIds: ["acme-web"] },
  ]);
  await selector(page, "acme-web").click();
  await page.getByRole("menuitemradio", { name: "design-system" }).click();
  await emails(page).fill("maya@acme.com,");
  await expect(pills(page).first()).toHaveAttribute("data-problem", "invited");
});

test("while sending nothing can be pressed twice, and a failed send keeps the pills and can be tried again", async ({
  page,
}) => {
  await open(page, { team: { send: "pending" } });
  await emails(page).fill("maya@acme.com, sam@acme.com,");
  await send(page, "Send 2 invites").click();
  await expect(
    page.getByRole("status").filter({ hasText: "Sending" }),
  ).toBeVisible();
  await expect(send(page, "Send 2 invites")).toHaveCount(0);
  await expect(emails(page)).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Remove maya@acme.com" }),
  ).toBeDisabled();
  await expect(selector(page)).toBeDisabled();
  await expect(
    page.getByRole("button", { name: "Finish setup" }),
  ).toBeEnabled();
  expect(await actions(page, "invite-send")).toHaveLength(1);

  await open(page, { team: { send: "fail" } });
  await emails(page).fill("maya@acme.com, sam@acme.com,");
  await send(page, "Send 2 invites").click();
  const toast = page.getByRole("alert");
  await expect(toast).toContainText("Couldn’t send the invites.");
  await expect(pills(page)).toHaveCount(2);
  await expect(invited(page)).toHaveCount(0);
  await setOnboarding(page, { team: {} });
  await toast.getByRole("button", { name: "Try again" }).click();
  await expect(invited(page)).toHaveText(["maya@acme.com", "sam@acme.com"]);
  await expect(pills(page)).toHaveCount(0);
  await expect(toast).toHaveCount(0);
});

test("what the server refuses stays in the field: a refused email blocks them all, a failed delivery keeps only that pill", async ({
  page,
}) => {
  await open(page, {
    team: {
      send: {
        sent: [],
        problems: [{ email: "sam@acme.com", reason: "invited" }],
      },
    },
  });
  await emails(page).fill("maya@acme.com, sam@acme.com,");
  await send(page, "Send 2 invites").click();
  await expect(page.getByRole("alert")).toHaveText(
    "sam@acme.com is already invited.",
  );
  await expect(pills(page)).toHaveText(["maya@acme.com", "sam@acme.com"]);
  await expect(pills(page).nth(1)).toHaveAttribute("data-problem", "invited");
  await expect(invited(page)).toHaveCount(0);
  await page.getByRole("button", { name: "Remove sam@acme.com" }).click();
  await setOnboarding(page, {
    team: { send: { sent: ["maya@acme.com"], failed: ["lee@acme.com"] } },
  });
  await emails(page).fill("lee@acme.com,");
  await send(page, "Send 2 invites").click();
  await expect(page.getByRole("alert")).toContainText(
    "Couldn’t send the invites.",
  );
  await expect(pills(page)).toHaveText(["lee@acme.com"]);
  await expect(invited(page)).toHaveText(["maya@acme.com"]);
});

test("the project selector offers all projects first, then each one, and picks one", async ({
  page,
}) => {
  await open(page);
  await selector(page).click();
  const items = page.getByRole("menuitemradio");
  await expect(items).toHaveText(["All projects", ...names]);
  await expect(items.first()).toHaveAttribute("aria-checked", "true");
  expect(await violations(page)).toEqual([]);
  await page.keyboard.press("Escape");
  await expect(page.getByRole("menu")).toHaveCount(0);
  await selector(page).click();
  await page.getByRole("heading", { name: "Who’s on your team?" }).click();
  await expect(page.getByRole("menu")).toHaveCount(0);
  await selector(page).click();
  await items.nth(2).click();
  await expect(selector(page, "design-system")).toHaveText("design-system");
  await selector(page, "design-system").click();
  await expect(items.nth(2)).toHaveAttribute("aria-checked", "true");
  await expect(items.first()).toHaveAttribute("aria-checked", "false");
});

test("Copy link copies a link for the current project choice and says so for a moment", async ({
  page,
}) => {
  await page.clock.install();
  await open(page, { team: { link: "https://thencee.example/join/one" } });
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  await expect(page.getByRole("button", { name: "Copy link" })).toHaveCount(0);
  expect(await onboardingCopied(page)).toEqual([
    "https://thencee.example/join/one",
  ]);
  expect(await actions(page, "invite-link")).toEqual([{ projectIds: all }]);
  await page.clock.fastForward(2100);
  await expect(page.getByRole("button", { name: "Copy link" })).toBeVisible();
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await actions(page, "invite-link")).toHaveLength(1);
  await page.clock.fastForward(2100);
  await selector(page).click();
  await page.getByRole("menuitemradio", { name: "mobile-app" }).click();
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await actions(page, "invite-link")).toEqual([
    { projectIds: all },
    { projectIds: ["mobile-app"] },
  ]);
});

test("when copying is refused the toast shows the link, and when the link cannot be made it offers another try", async ({
  page,
}) => {
  await open(page, {
    team: { link: "https://thencee.example/join/one" },
    clipboard: false,
  });
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByRole("alert")).toHaveText(
    "Couldn’t copy. Select the link: thencee.example/join/one",
  );
  await expect(page.getByText("Link copied")).toHaveCount(0);

  await open(page, { team: { link: null } });
  await page.getByRole("button", { name: "Copy link" }).click();
  const toast = page.getByRole("alert");
  await expect(toast).toContainText("Couldn’t make the invite link.");
  await setOnboarding(page, {
    team: { link: "https://thencee.example/join/two" },
  });
  await toast.getByRole("button", { name: "Try again" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await onboardingCopied(page)).toEqual([
    "https://thencee.example/join/two",
  ]);
});

test("a server that cannot send email shows the link itself and no way to send", async ({
  page,
}) => {
  await open(page, {
    team: { email: false, link: "https://thencee.example/join/one" },
  });
  await expect(
    page.getByText("Invite link · One use · Expires in 24 hours"),
  ).toBeVisible();
  await expect(
    page.getByText("https://thencee.example/join/one"),
  ).toBeVisible();
  await expect(emails(page)).toHaveCount(0);
  await expect(send(page)).toHaveCount(0);
  expect(await violations(page)).toEqual([]);
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await onboardingCopied(page)).toEqual([
    "https://thencee.example/join/one",
  ]);
  await setOnboarding(page, {
    team: { email: false, link: "https://thencee.example/join/two" },
  });
  await selector(page).click();
  await page.getByRole("menuitemradio", { name: "acme-web" }).click();
  await expect(
    page.getByText("https://thencee.example/join/two"),
  ).toBeVisible();
  expect(await actions(page, "invite-link")).toEqual([
    { projectIds: all },
    { projectIds: ["acme-web"] },
  ]);
});

test("more pills than fit on a line wrap, and the area scrolls before it moves the bar", async ({
  page,
}) => {
  await open(page);
  const bar = page.locator(".ob-invite__bar");
  const before = await bar.boundingBox();
  const many = Array.from(
    { length: 24 },
    (_, index) => `person${index}@acme.com`,
  );
  await emails(page).fill(`${many.join(", ")},`);
  await expect(pills(page)).toHaveCount(24);
  const first = await pills(page).first().boundingBox();
  const fourth = await pills(page).nth(3).boundingBox();
  expect(fourth!.y).toBeGreaterThan(first!.y);
  expect(await bar.boundingBox()).toEqual(before);
  const area = page.locator(".ob-invite__emails");
  expect(
    await area.evaluate((node) => node.scrollHeight > node.clientHeight),
  ).toBe(true);
  await expect(emails(page)).toBeInViewport();
  await expect(send(page, "Send 24 invites")).toBeEnabled();
  for (const email of many.slice(1))
    await page
      .getByRole("button", { name: `Remove ${email}`, exact: true })
      .click();
  await expect(send(page)).toBeEnabled();
  await page.getByRole("button", { name: `Remove ${many[0]}` }).click();
  await expect(send(page)).toBeDisabled();
  await expect(page.getByText("Add emails, separated by commas")).toBeVisible();
});

test("a long invited list scrolls inside its block and fades at the bottom", async ({
  page,
}) => {
  await open(page, {
    team: {
      invited: ["kai", "noor", "priya", "lee", "maya", "sam"].map(
        (name) => `${name}@acme.com`,
      ),
    },
  });
  await expect(invited(page)).toHaveCount(6);
  const list = page.locator(".ob-invited__frame > ul");
  expect(
    await list.evaluate((node) => node.scrollHeight > node.clientHeight),
  ).toBe(true);
  await expect(page.locator(".ob-invited__frame > i")).toBeVisible();
  await invited(page).last().scrollIntoViewIfNeeded();
  await expect(invited(page).last()).toBeInViewport();
  const footer = await page
    .getByRole("button", { name: "Finish setup" })
    .boundingBox();
  const frame = await page.locator(".ob-invited__frame").boundingBox();
  expect(frame!.y + frame!.height).toBeLessThanOrEqual(footer!.y);
});

test("Finish setup works with nobody invited, and Back returns to Try a prompt", async ({
  page,
}) => {
  await open(page);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(
    page.getByRole("heading", { name: "Want to see it work?" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Invite team" }).click();
  await expect(emails(page)).toBeFocused();
  await emails(page).fill("maya@acme");
  await page.getByRole("button", { name: "Finish setup" }).click();
  await page.getByRole("button", { name: "Open Thencee" }).click();
  await expect
    .poll(async () => (await actions(page, "complete")).length)
    .toBe(1);
  expect(await actions(page, "invite-send")).toEqual([]);
});

test("someone setting up just for themselves finishes from Try a prompt and never sees Invite", async ({
  page,
}) => {
  await open(page, { draft: { setup: "solo", at: "prompt" } }).catch(() => {});
  await expect(
    page.getByRole("heading", { name: "Want to see it work?" }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Finish setup" }).click();
  await page.getByRole("button", { name: "Open Thencee" }).click();
  await expect
    .poll(async () => (await actions(page, "complete")).length)
    .toBe(1);
  expect(await actions(page, "invites")).toEqual([]);
});

test("with one project the selector is that project’s name, with no menu and no “All projects”", async ({
  page,
}) => {
  const [web] = chosen;
  await open(page, {
    catalog: [{ id: web.projectId, name: "Acme Platform", role: "owner" }],
    draft: { projects: [web], selected: [web.path] },
  });
  const label = page.locator(".ob-invite__project");
  await expect(label).toHaveText("Acme Platform");
  await expect(label).not.toHaveCSS("cursor", "pointer");
  await expect(page.getByText("All projects")).toHaveCount(0);
  await expect(page.getByRole("button", { name: /^Invite to/ })).toHaveCount(0);
  expect(await violations(page)).toEqual([]);
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await actions(page, "invite-link")).toEqual([
    { projectIds: ["acme-web"] },
  ]);
  await emails(page).fill("maya@acme.com,");
  await send(page).click();
  await expect(invited(page)).toHaveText(["maya@acme.com"]);
  expect(await actions(page, "invite-send")).toEqual([
    { emails: ["maya@acme.com"], projectIds: ["acme-web"] },
  ]);
});

test("two folders for one project show a single name on a link-only server", async ({
  page,
}) => {
  const [web, design] = chosen;
  const link = "https://thencee.example/join/one";
  const name =
    "Acme Platform — shared documentation and tooling for the engineering team";
  await page.setViewportSize({ width: 900, height: 640 });
  await open(page, {
    team: { email: false, batch: true, link },
    draft: {
      catalog: [{ id: web.projectId, name, role: "owner" }],
      projects: [web, { ...design, projectId: web.projectId }],
      selected: [web.path, design.path],
    },
  });
  await expect(page.locator(".ob-invite__project")).toHaveText(name);
  await expect(page.locator(".ob-invite__project")).toHaveAttribute(
    "title",
    name,
  );
  await expect(page.getByRole("button", { name: /^Invite to/ })).toHaveCount(0);
  await expect(page.getByText(link)).toBeVisible();
  expect(await actions(page, "invites")).toEqual([
    { projectIds: [web.projectId] },
  ]);
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await onboardingCopied(page)).toEqual([link]);
  expect(await actions(page, "invite-link")).toEqual([
    { projectIds: [web.projectId] },
  ]);
});

test("a project removed during retry cannot keep the old invite destination", async ({
  page,
}) => {
  const [web, design] = chosen;
  const previousLink = "https://thencee.example/join/design";
  const nextLink = "https://thencee.example/join/web";
  await page.clock.install();
  await open(page, {
    team: { link: previousLink, send: "fail" },
    draft: { projects: [web, design], selected: [web.path, design.path] },
  });
  await selector(page).click();
  await page.getByRole("menuitemradio", { name: design.name }).click();
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  await emails(page).fill("maya@acme.com,");
  await send(page).click();
  await expect(page.getByRole("button", { name: "Try again" })).toBeVisible();

  await setOnboarding(page, {
    team: { link: nextLink },
    job: { step: "retrying", projects: [web, { ...design, projectId: null }] },
  });
  await page.clock.runFor(2200);
  await expect(page.locator(".ob-invite__project")).toHaveText(web.name);
  await expect(page.getByRole("button", { name: "Try again" })).toHaveCount(0);
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await onboardingCopied(page)).toEqual([previousLink, nextLink]);
  expect(await actions(page, "invite-link")).toEqual([
    { projectIds: [design.projectId] },
    { projectIds: [web.projectId] },
  ]);
  await send(page).click();
  await expect(invited(page)).toHaveText(["maya@acme.com"]);
  expect(await actions(page, "invite-send")).toEqual([
    { emails: ["maya@acme.com"], projectIds: [design.projectId] },
    { emails: ["maya@acme.com"], projectIds: [web.projectId] },
  ]);
});

test("a server that takes one project at a time offers each project and no “All projects”", async ({
  page,
}) => {
  await open(page, { team: { batch: false } });
  await expect(selector(page, "acme-web")).toHaveText("acme-web");
  await selector(page, "acme-web").click();
  await expect(page.getByRole("menuitemradio")).toHaveText(names);
  await page.getByRole("menuitemradio", { name: "mobile-app" }).click();
  await emails(page).fill("maya@acme.com,");
  await send(page).click();
  await expect(invited(page)).toHaveText(["maya@acme.com"]);
  await page.getByRole("button", { name: "Copy link" }).click();
  await expect(page.getByText("Link copied")).toBeVisible();
  expect(await actions(page, "invite-send")).toEqual([
    { emails: ["maya@acme.com"], projectIds: ["mobile-app"] },
  ]);
  expect(await actions(page, "invite-link")).toEqual([
    { projectIds: ["mobile-app"] },
  ]);
});
