import type { Page } from "@playwright/test";
import {
  signedOut,
  type SignedOutOptions,
} from "../ui/fixtures/onboarding-2.js";

/**
 * How to put the app in each designed state, keyed by the frame's name in
 * docs/onboarding-2-frames.md, with the sample data the frame shows. Each
 * milestone adds its own states; a frame with no entry is reported as not
 * built yet.
 */
export type StateOpener = (page: Page) => Promise<void>;

const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name }).waitFor();

function signIn(
  options: SignedOutOptions,
  then: (page: Page) => Promise<unknown>,
): StateOpener {
  return async (page) => {
    await signedOut(page, options);
    await then(page);
  };
}

const email = (page: Page, value: string) =>
  page.getByRole("textbox", { name: "Email" }).fill(value);
const server = async (page: Page, value?: string) => {
  await page.getByRole("button", { name: "Connect to your server" }).click();
  await heading(page, "Connect to your server");
  if (value !== undefined) {
    await page.getByRole("textbox", { name: "Server address" }).fill(value);
    await page.getByRole("button", { name: "Connect server" }).click();
  }
};
const options = async (page: Page) => {
  await heading(page, "Sign in to Thencee");
  await page
    .getByRole("button", { name: "Continue with GitHub" })
    .and(page.locator(":enabled"))
    .waitFor();
};

export const states: Record<string, StateOpener> = {
  "00 Startup · 01 Loading": signIn({ startup: "pending" }, (page) =>
    heading(page, "Opening Thencee"),
  ),
  "00 Startup · 02 Could not start": signIn({ startup: "failed" }, (page) =>
    heading(page, "Thencee couldn’t start"),
  ),
  "00 Location · 01 Not in Applications": signIn({ location: true }, (page) =>
    heading(page, "Move Thencee to Applications"),
  ),
  "00 Location · 02 Still not found": signIn(
    { location: true },
    async (page) => {
      await page.getByRole("button", { name: "Check again" }).click();
      await page.getByRole("alert").getByText("Open the copy").waitFor();
    },
  ),
  "01 Sign in · 01 Default": signIn({}, options),
  "01 Sign in · 02 Email entered": signIn({}, async (page) => {
    await options(page);
    await email(page, "maya@acme.dev");
    await page.getByRole("heading").click();
  }),
  "01 Sign in · 03 GitHub · waiting for browser": signIn({}, async (page) => {
    await options(page);
    await page.getByRole("button", { name: "Continue with GitHub" }).click();
    await heading(page, "Finish in your browser");
  }),
  "01 Sign in · 04 Enter code": signIn({}, async (page) => {
    await options(page);
    await email(page, "maya@acme.dev");
    await page.getByRole("button", { name: "Continue with email" }).click();
    await heading(page, "Check your inbox");
  }),
  "01 Sign in · 05 Invalid email": signIn({}, async (page) => {
    await options(page);
    await email(page, "maya@acme");
    await page.keyboard.press("Enter");
    await page.getByRole("alert").getByText("Enter a valid email").waitFor();
    await page.getByRole("heading").click();
  }),
  "01 Sign in · 06 Code incorrect or expired": signIn(
    { complete: "other" },
    async (page) => {
      await options(page);
      await email(page, "maya@acme.dev");
      await page.getByRole("button", { name: "Continue with email" }).click();
      await heading(page, "Check your inbox");
      await page.keyboard.type("123456");
      await page.getByRole("alert").getByText("That code is wrong").waitFor();
    },
  ),
  "01 Sign in · 07 Loading sign-in options": signIn({ methods: null }, (page) =>
    heading(page, "Sign in to Thencee"),
  ),
  "01 Sign in · 08 Server · Address": signIn({}, async (page) => {
    await options(page);
    await server(page);
    await page.getByRole("heading").click();
  }),
  "01 Sign in · 09 Server · Invalid address": signIn({}, async (page) => {
    await options(page);
    await server(page, "https//invalid");
    await page.getByRole("alert").getByText("Enter a valid address").waitFor();
    await page.getByRole("heading").click();
  }),
  "01 Sign in · 10 Server · Can’t reach": signIn({}, async (page) => {
    await options(page);
    await page.evaluate(() => {
      (
        window as unknown as { onboarding2: { options: SignedOutOptions } }
      ).onboarding2.options.reach = "unreachable";
    });
    await server(page, "https://thencee.acme.test");
    await heading(page, "Can’t reach your server");
  }),
  "01 Sign in · 11 Couldn’t save connection": signIn(
    { configure: "other" },
    async (page) => {
      await options(page);
      await email(page, "maya@acme.dev");
      await page.keyboard.press("Enter");
      await page.getByRole("alert").getByText("Couldn’t save").waitFor();
      await page.getByRole("heading").click();
    },
  ),
  "01 Sign in · 12 No sign-in methods": signIn(
    { methods: { github: false, emailCode: false } },
    (page) => heading(page, "No way to sign in yet"),
  ),
  "01 Sign in · 13 Keychain denied": signIn(
    { begin: "keychain_denied" },
    async (page) => {
      await options(page);
      await page.getByRole("button", { name: "Continue with GitHub" }).click();
      await heading(page, "Can’t access Keychain");
    },
  ),
  "01 Sign in · 14 Keychain locked": signIn(
    { begin: "keychain_locked" },
    async (page) => {
      await options(page);
      await page.getByRole("button", { name: "Continue with GitHub" }).click();
      await heading(page, "Unlock your keychain");
    },
  ),
  "01 Sign in · 15 Invite on another server": signIn(
    {
      inviteLink: `orka://join/${"a".repeat(48)}?server=https%3A%2F%2Fprivate.example.test`,
    },
    (page) => heading(page, "You’re invited to a project"),
  ),
};
