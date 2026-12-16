import { AxeBuilder } from "@axe-core/playwright";
import {
  onboardingCalls,
  setOnboarding,
  signedOut,
  type OnboardingWindow,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, exact: true });
const github = (page: Page) =>
  page.getByRole("button", { name: "Continue with GitHub" });
const emailButton = (page: Page) =>
  page.getByRole("button", { name: "Continue with email" });
const email = (page: Page) => page.getByRole("textbox", { name: "Email" });
const address = (page: Page) =>
  page.getByRole("textbox", { name: "Server address" });
const toast = (page: Page) => page.getByRole("alert");
const digits = (page: Page) =>
  page.getByRole("group", { name: "Sign-in code" }).getByRole("textbox");

async function open(page: Page, options: SignedOutOptions = {}) {
  await signedOut(page, options);
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  await expect(github(page)).toBeEnabled();
}
async function requestCode(page: Page, options: SignedOutOptions = {}) {
  await open(page, options);
  await email(page).fill("maya@acme.dev");
  await emailButton(page).click();
  await expect(heading(page, "Check your inbox")).toBeVisible();
}
async function openServer(page: Page) {
  await page.getByRole("button", { name: "Connect to your server" }).click();
  await expect(heading(page, "Connect to your server")).toBeVisible();
}
const isSolid = (page: Page, name: string) =>
  page
    .getByRole("button", { name })
    .evaluate((button) => button.classList.contains("ui-button--primary"));

test("one screen offers GitHub and an email code, and nothing else", async ({
  page,
}) => {
  await open(page);
  expect(await isSolid(page, "Continue with GitHub")).toBe(true);
  expect(await isSolid(page, "Continue with email")).toBe(false);
  await expect(page.getByText(/password|magic link|welcome back/i)).toHaveCount(
    0,
  );
  await expect(page.locator('input[type="password"]')).toHaveCount(0);
  await email(page).fill("maya@acme.dev");
  expect(await isSolid(page, "Continue with GitHub")).toBe(false);
  expect(await isSolid(page, "Continue with email")).toBe(true);
  const { violations } = await new AxeBuilder({ page })
    .exclude(".ob-shell__right")
    .analyze();
  expect(violations).toEqual([]);
});

test("the terms and privacy links hand off to the browser", async ({
  page,
}) => {
  await open(page);
  await page.getByRole("link", { name: "Terms" }).click();
  await page.getByRole("link", { name: "Privacy Policy" }).click();
  expect(await onboardingCalls(page, "open_legal_link")).toEqual([
    { document: "terms" },
    { document: "privacy" },
  ]);
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
});

test("an email code signs in from the keyboard alone", async ({ page }) => {
  await open(page, { code: "123456" });
  await email(page).fill("maya@acme.dev");
  await page.keyboard.press("Enter");
  await expect(heading(page, "Check your inbox")).toBeVisible();
  await expect(
    page.getByText("Enter the 6-digit code sent to maya@acme.dev"),
  ).toBeVisible();
  await expect(page.getByText(/Terms/)).toHaveCount(0);
  expect(await onboardingCalls(page, "begin_sign_in")).toEqual([
    { method: "magic-link", email: "maya@acme.dev" },
  ]);
  await expect(digits(page).first()).toBeFocused();
  await page.keyboard.type("123456");
  await expect(heading(page, "Check your inbox")).toHaveCount(0);
  expect(await onboardingCalls(page, "complete_sign_in")).toEqual([
    { callback: null, code: "123456" },
  ]);
});

test("a wrong code says so, clears the boxes and accepts a pasted retry", async ({
  page,
}) => {
  await requestCode(page, { code: "123456" });
  await page.keyboard.type("000000");
  await expect(toast(page)).toHaveText("That code is wrong or expired.");
  await expect(digits(page).first()).toBeFocused();
  for (const box of await digits(page).all()) await expect(box).toHaveValue("");
  await page.keyboard.press("1");
  await expect(toast(page)).toHaveCount(0);
  await page.keyboard.press("Backspace");
  await digits(page)
    .first()
    .evaluate((box) => {
      const data = new DataTransfer();
      data.setData("text", "123 456");
      box.dispatchEvent(
        new ClipboardEvent("paste", {
          clipboardData: data,
          bubbles: true,
          cancelable: true,
        }),
      );
    });
  await expect(heading(page, "Check your inbox")).toHaveCount(0);
  expect((await onboardingCalls(page, "complete_sign_in")).at(-1)).toEqual({
    callback: null,
    code: "123456",
  });
});

test("an invalid email is marked, explained and never sent", async ({
  page,
}) => {
  await open(page);
  await email(page).fill("maya@acme");
  await emailButton(page).click();
  await expect(toast(page)).toHaveText("Enter a valid email address");
  await expect(email(page)).toHaveAttribute("aria-invalid", "true");
  expect(await onboardingCalls(page, "begin_sign_in")).toEqual([]);
  await page.waitForTimeout(5200);
  await expect(toast(page)).toBeVisible();
  await email(page).fill("maya@acme.dev");
  await expect(toast(page)).toHaveCount(0);
  await expect(email(page)).not.toHaveAttribute("aria-invalid", "true");
});

test("resend asks for a new code and a different email returns with the address kept", async ({
  page,
}) => {
  await requestCode(page);
  await page.getByRole("button", { name: "Resend code" }).click();
  await expect(heading(page, "Check your inbox")).toBeVisible();
  expect(await onboardingCalls(page, "begin_sign_in")).toHaveLength(2);
  await page.getByRole("button", { name: "Use a different email" }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  await expect(email(page)).toHaveValue("maya@acme.dev");
  expect(await onboardingCalls(page, "cancel_sign_in")).toHaveLength(1);
});

test("a code request in flight is restored after the window restarts", async ({
  page,
}) => {
  await signedOut(page, { pendingEmail: "maya@acme.dev", code: "123456" });
  await expect(heading(page, "Check your inbox")).toBeVisible();
  await expect(page.getByText("sent to maya@acme.dev")).toBeVisible();
  await digits(page).first().click();
  await page.keyboard.type("123456");
  await expect(heading(page, "Check your inbox")).toHaveCount(0);
});

test("GitHub waits for the browser, can reopen it, and finishes on the callback", async ({
  page,
}) => {
  await open(page);
  await github(page).click();
  await expect(heading(page, "Finish in your browser")).toBeVisible();
  await expect(
    page.getByText("GitHub sign-in is open in your browser."),
  ).toBeVisible();
  await page.getByRole("button", { name: "Reopen GitHub" }).click();
  expect(await onboardingCalls(page, "begin_sign_in")).toEqual([
    { method: "github", email: null },
    { method: "github", email: null },
  ]);
  await page.evaluate(() => {
    (window as unknown as OnboardingWindow).onboarding2.link =
      "orka://auth/callback?code=11111111-1111-4111-8111-111111111111";
  });
  await expect(heading(page, "Finish in your browser")).toHaveCount(0, {
    timeout: 10_000,
  });
  expect(await onboardingCalls(page, "complete_sign_in")).toHaveLength(1);
});

test("Back from GitHub cancels the attempt and keeps sign-in usable", async ({
  page,
}) => {
  await open(page);
  await github(page).click();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  expect(await onboardingCalls(page, "cancel_sign_in")).toHaveLength(1);
  await expect(github(page)).toBeEnabled();
});

test("sign-in options load before GitHub can be used", async ({ page }) => {
  await signedOut(page, { methods: null });
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  await expect(github(page)).toBeDisabled();
  await expect(emailButton(page)).toBeEnabled();
});

test("when Thencee Cloud cannot be reached, signing in says so and retries from the toast", async ({
  page,
}) => {
  await open(page, { begin: "unreachable" });
  await email(page).fill("maya@acme.dev");
  await emailButton(page).click();
  await expect(toast(page)).toContainText("Couldn’t reach Thencee Cloud.");
  await expect(toast(page)).not.toContainText("save your connection");
  await expect(email(page)).toHaveValue("maya@acme.dev");
  await setOnboarding(page, { begin: "" });
  await toast(page).getByRole("button", { name: "Try again" }).click();
  await expect(heading(page, "Check your inbox")).toBeVisible();
});

test("when Thencee Cloud cannot be reached, a code is not called wrong or expired", async ({
  page,
}) => {
  await open(page);
  await email(page).fill("maya@acme.dev");
  await emailButton(page).click();
  await expect(heading(page, "Check your inbox")).toBeVisible();
  await setOnboarding(page, { complete: "unreachable" });
  await page.keyboard.type("123456");
  await expect(toast(page)).toContainText("Couldn’t reach Thencee Cloud.");
  await expect(toast(page)).not.toContainText("wrong or expired");
});

test("a failed connection save keeps the email and retries from the toast", async ({
  page,
}) => {
  await open(page, { configure: "other" });
  await email(page).fill("maya@acme.dev");
  await emailButton(page).click();
  await expect(toast(page)).toContainText("Couldn’t save your connection.");
  await expect(email(page)).toHaveValue("maya@acme.dev");
  await setOnboarding(page, { configure: "" });
  await toast(page).getByRole("button", { name: "Try again" }).click();
  await expect(heading(page, "Check your inbox")).toBeVisible();
});

test("a server address is checked before it is saved", async ({ page }) => {
  await open(page);
  await openServer(page);
  await expect(address(page)).toHaveAttribute(
    "placeholder",
    "https://thencee.your-team.com",
  );
  await address(page).fill("https//invalid");
  await page.getByRole("button", { name: "Connect server" }).click();
  await expect(toast(page)).toHaveText(
    "Enter a valid address, such as https://thencee.your-team.com.",
  );
  expect(await onboardingCalls(page, "configure")).toEqual([]);
  await address(page).fill("https://thencee.acme.test");
  await expect(toast(page)).toHaveCount(0);
  await page.keyboard.press("Enter");
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  expect(await onboardingCalls(page, "configure")).toEqual([
    {
      config: expect.objectContaining({
        apiUrl: "https://thencee.acme.test",
        mode: "self-hosted",
      }),
    },
  ]);
});

test("an unreachable server has its own screen and leads back to the address", async ({
  page,
}) => {
  await open(page);
  await openServer(page);
  await setOnboarding(page, { reach: "unreachable" });
  await address(page).fill("https://thencee.acme.test");
  await page.getByRole("button", { name: "Connect server" }).click();
  await expect(heading(page, "Can’t reach your server")).toBeVisible();
  await expect(
    page.getByText("Check the address and your connection."),
  ).toBeVisible();
  expect(await onboardingCalls(page, "configure")).toEqual([]);
  await page.getByRole("button", { name: "Edit server address" }).click();
  await expect(address(page)).toHaveValue("https://thencee.acme.test");
  await page.getByRole("button", { name: "Connect server" }).click();
  await expect(heading(page, "Can’t reach your server")).toBeVisible();
  await setOnboarding(page, { reach: "" });
  await page.getByRole("button", { name: "Try again" }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
});

test("the server screen returns to Thencee Cloud either way", async ({
  page,
}) => {
  await open(page);
  await openServer(page);
  await address(page).fill("not an address");
  await page.getByRole("button", { name: "Sign in to Thencee Cloud" }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  await expect(github(page)).toBeEnabled();
  await openServer(page);
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
});

test("a password-only self-hosted server signs in with its advertised method", async ({
  page,
}) => {
  await open(page);
  await openServer(page);
  await setOnboarding(page, {
    methods: { github: false, emailCode: false, password: true },
  });
  await address(page).fill("https://thencee.acme.test");
  await page.getByRole("button", { name: "Connect server" }).click();
  await expect(page.getByLabel("Password", { exact: true })).toBeVisible();
  await expect(github(page)).toHaveCount(0);
  await expect(emailButton(page)).toHaveCount(0);
  await email(page).fill("maya@acme.dev");
  await page.getByLabel("Password", { exact: true }).fill("fixture-password");
  await page.getByRole("button", { name: "Sign in", exact: true }).click();
  await expect(heading(page, "Sign in to Thencee")).toHaveCount(0);
  expect(await onboardingCalls(page, "sign_in")).toEqual([
    { email: "maya@acme.dev", password: "fixture-password" },
  ]);
});

test("a server with no supported sign-in method says so and offers another server", async ({
  page,
}) => {
  await signedOut(page, { methods: { github: false, emailCode: false } });
  await expect(heading(page, "No way to sign in yet")).toBeVisible();
  await expect(
    page.getByText(
      "This server has no sign-in methods turned on. Ask its admin, or change server.",
    ),
  ).toBeVisible();
  await expect(page.locator('input[type="password"]')).toHaveCount(0);
  await page.getByRole("button", { name: "Change server" }).click();
  await expect(heading(page, "Connect to your server")).toBeVisible();
});

for (const [problem, title, line] of [
  [
    "keychain_denied",
    "Can’t access Keychain",
    "Allow Thencee’s Keychain request to save your sign-in.",
  ],
  [
    "keychain_locked",
    "Unlock your keychain",
    "Unlock your login keychain in the macOS prompt.",
  ],
] as const)
  test(`${problem} recovers without asking for the code again`, async ({
    page,
  }) => {
    await requestCode(page, { complete: problem });
    await page.keyboard.type("123456");
    await expect(heading(page, title)).toBeVisible();
    await expect(page.getByText(line)).toBeVisible();
    await page.getByRole("button", { name: "Try again" }).click();
    await expect(heading(page, title)).toHaveCount(0);
    expect(await onboardingCalls(page, "retry_sign_in_storage")).toHaveLength(
      1,
    );
    expect(await onboardingCalls(page, "complete_sign_in")).toHaveLength(1);
  });

test("Keychain trouble offers a way back to sign-in", async ({ page }) => {
  await open(page, { begin: "keychain_denied" });
  await github(page).click();
  await expect(heading(page, "Can’t access Keychain")).toBeVisible();
  await page.getByRole("button", { name: "Back to sign-in" }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
});

const invite = `orka://join/${"a".repeat(48)}?server=https%3A%2F%2Fprivate.example.test`;

test("an invite on another server asks before switching to it", async ({
  page,
}) => {
  await signedOut(page, { inviteLink: invite });
  await expect(heading(page, "You’re invited to a project")).toBeVisible();
  await expect(
    page.getByText(
      "The invite is on private.example.test. Sign in there to join.",
    ),
  ).toBeVisible();
  expect(await onboardingCalls(page, "switch_service")).toEqual([]);
  await page
    .getByRole("button", { name: "Sign in to private.example.test" })
    .click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  expect(await onboardingCalls(page, "switch_service")).toEqual([
    {
      config: expect.objectContaining({
        apiUrl: "https://private.example.test",
        mode: "self-hosted",
      }),
    },
  ]);
});

test("an invite on another server can be dismissed", async ({ page }) => {
  await signedOut(page, { inviteLink: invite });
  await page.getByRole("button", { name: "Dismiss invite" }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeVisible();
  expect(await onboardingCalls(page, "switch_service")).toEqual([]);
});

test("every sign-in screen moves focus to its heading", async ({ page }) => {
  await open(page);
  await expect(heading(page, "Sign in to Thencee")).toBeFocused();
  await github(page).click();
  await expect(heading(page, "Finish in your browser")).toBeFocused();
  await page.getByRole("button", { name: "Back", exact: true }).click();
  await openServer(page);
  await expect(heading(page, "Connect to your server")).toBeFocused();
});

/** Names the assistants a change left to sign out once, without taking
 * focus, and opens Connections, which says how to sign each one out. */
async function signOutsNamed(page: Page, names: string, steps: string[]) {
  const notice = page.locator("[data-orka-toast]");
  await expect(notice.getByRole("status")).toHaveText(
    `Sign ${names} out of Thencee`,
  );
  await expect(notice.locator(":focus")).toHaveCount(0);
  await notice.getByRole("button", { name: "Connections" }).click();
  const connections = page.getByRole("dialog", {
    name: "Connections",
    exact: true,
  });
  for (const step of steps)
    await expect(connections.getByText(step)).toBeInViewport();
  await connections.getByRole("button", { name: "Done", exact: true }).click();
  await expect(connections).toHaveCount(0);
  await page.waitForTimeout(1300);
  await expect(notice).toHaveCount(0);
}

const antigravitySignOut =
  "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.";

test("choosing another server names the assistants it leaves to sign out", async ({
  page,
}) => {
  await open(page, { signOutsLeft: ["antigravity"] });
  await openServer(page);
  await address(page).fill("https://thencee.acme.test");
  await page.getByRole("button", { name: "Connect server" }).click();
  await expect(heading(page, "Sign in to Thencee")).toBeFocused();
  await signOutsNamed(page, "Antigravity", [antigravitySignOut]);
});

test("signing in as another account names the assistants it leaves to sign out during setup", async ({
  page,
}) => {
  await requestCode(page, { signOutsLeft: ["claude", "antigravity"] });
  await page.keyboard.type("123456");
  await expect(heading(page, "Who are you?")).toBeVisible();
  await signOutsNamed(page, "Claude Code and Antigravity", [
    "Couldn’t sign Claude Code out of Thencee.",
    antigravitySignOut,
  ]);
});
