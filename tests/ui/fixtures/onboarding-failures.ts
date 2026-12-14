import { expect, type Locator, type Page } from "@playwright/test";
import {
  history,
  onboardingCalls,
  openLink,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./onboarding-2.js";

export type Layout = "footer" | "floating" | "dialog" | "modal";
export interface Failure {
  name: string;
  event: string;
  message: string;
  layout: Layout;
  input: boolean;
  action?: boolean;
  cue?: (page: Page) => Locator;
  fix?: (page: Page) => Promise<unknown>;
  calls?: (page: Page) => Promise<number>;
  stays?: {
    works: SignedOutOptions;
    change: (page: Page) => Promise<unknown>;
    again?: (page: Page) => Promise<unknown>;
  };
  open: (page: Page) => Promise<unknown>;
  trigger: (page: Page) => Promise<unknown>;
  signIn?: (page: Page) => Promise<unknown>;
}

export const web = history.find(({ name }) => name === "acme-web")!;
export const chosen = history
  .filter(({ name }) =>
    ["acme-web", "design-system", "mobile-app"].includes(name),
  )
  .map((project) => ({ ...project, projectId: project.name }));
export const invite = (projectName = "acme-web") => [
  {
    projectId: "11111111-1111-4111-8111-111111111111",
    projectName,
    inviterName: "Maya",
    members: 4,
  },
];
export const preview = (projectName = "acme-web") => ({
  status: "available",
  projectName,
  invitedBy: "Maya",
  teammates: 4,
});
export const joinLink = `orka://join/${"8f2c".repeat(12)}`;
export const longName =
  "acme-payments-reconciliation-service-for-enterprise-billing";
export const longLink = `https://thencee.example/join/${"8fK2mQ4v9xR7".repeat(5)}`;

export const toast = (page: Page) => page.locator(".ob-toast");
export const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
export const box = async (locator: Locator) => (await locator.boundingBox())!;
export const counter =
  (page: Page, command: string, action?: string) => async () =>
    (await onboardingCalls(page, command)).filter(
      (args) => !action || args.action === action,
    ).length;

export async function later(
  page: Page,
  at: "agents" | "invite",
  options: SignedOutOptions = {},
) {
  await signedOut(page, {
    step: "syncing",
    ...options,
    draft: {
      setup: "team",
      at,
      reviewed: true,
      projects: chosen,
      selected: chosen.map(({ path }) => path),
      ...options.draft,
    },
  });
  await expect(page.getByRole("heading", { level: 1 })).toBeVisible();
}
export async function signIn(page: Page, options: SignedOutOptions = {}) {
  await signedOut(page, options);
  await expect(
    page.getByRole("heading", { name: "Sign in to Thencee" }),
  ).toBeVisible();
  await expect(button(page, "Continue with GitHub")).toBeEnabled();
}
export const emailField = (page: Page) =>
  page.getByRole("textbox", { name: "Email" });
/** Finishes a Thencee Cloud sign-in with an emailed code, which releases what was held while signed out. */
export async function finishSignIn(page: Page) {
  await expect(
    page.getByRole("heading", { name: "Sign in to Thencee" }),
  ).toBeVisible();
  await emailField(page).fill("maya@acme.dev");
  await button(page, "Continue with email").click();
  await typeCode(page);
}
async function typeCode(page: Page) {
  const inbox = page.getByRole("heading", { name: "Check your inbox" });
  await expect(inbox).toBeVisible();
  await page.keyboard.type("123456");
  await expect(inbox).toHaveCount(0);
}
export const emails = (page: Page, text: string) =>
  page.getByRole("textbox", { name: "Emails" }).fill(text);
export const serverField = (page: Page) =>
  page.getByRole("textbox", { name: "Server address" });
export const nameField = (page: Page) =>
  page.getByRole("textbox", { name: "Name" });
const addFolder = (page: Page) =>
  page
    .locator(".ob-projects__header")
    .getByRole("button", { name: "Add a folder" })
    .click();
export const blocked = history.map((row) =>
  row === history[2] ? { ...row, readable: false } : row,
);

export const failures: Failure[] = [
  {
    name: "sign in · invalid email",
    event: "sign_in:invalid_email",
    message: "Enter a valid email address",
    layout: "floating",
    input: true,
    cue: emailField,
    fix: (page) => emailField(page).fill("maya@acme.dev"),
    open: (page) => signIn(page),
    trigger: async (page) => {
      await emailField(page).fill("maya@acme");
      await button(page, "Continue with email").click();
    },
    signIn: finishSignIn,
  },
  {
    name: "sign in · wrong code",
    event: "sign_in:code_incorrect",
    message: "That code is wrong or expired.",
    layout: "floating",
    input: true,
    fix: (page) => page.keyboard.press("1"),
    open: async (page) => {
      await signIn(page, { code: "123456" });
      await emailField(page).fill("maya@acme.dev");
      await button(page, "Continue with email").click();
      await expect(
        page.getByRole("heading", { name: "Check your inbox" }),
      ).toBeVisible();
    },
    trigger: (page) => page.keyboard.type("000000"),
    signIn: typeCode,
  },
  {
    name: "sign in · invalid server address",
    event: "sign_in:invalid_server",
    message: "Enter a valid address, such as https://thencee.your-team.com.",
    layout: "floating",
    input: true,
    cue: serverField,
    fix: (page) => serverField(page).fill("https://thencee.acme.test"),
    open: async (page) => {
      await signIn(page);
      await button(page, "Connect to your server").click();
    },
    trigger: async (page) => {
      await serverField(page).fill("https//invalid");
      await button(page, "Connect server").click();
    },
    signIn: async (page) => {
      await button(page, "Sign in to Thencee Cloud").click();
      await finishSignIn(page);
    },
  },
  {
    name: "sign in · connection not saved",
    event: "sign_in:save_connection",
    message: "Couldn’t save your connection.",
    layout: "floating",
    input: false,
    action: true,
    calls: (page) => counter(page, "configure")(),
    open: async (page) => {
      await signIn(page, { configure: "other" });
      await emailField(page).fill("maya@acme.dev");
    },
    trigger: (page) => button(page, "Continue with email").click(),
    signIn: async (page) => {
      await setOnboarding(page, { configure: "" });
      await button(page, "Continue with email").click();
      await typeCode(page);
    },
  },
  {
    name: "location · still not found",
    event: "location:still_not_found",
    message: "Open the copy in Applications, then check again.",
    layout: "floating",
    input: true,
    open: async (page) => {
      await signedOut(page, { location: true });
      await expect(button(page, "Check again")).toBeEnabled();
    },
    trigger: (page) => button(page, "Check again").click(),
  },
  {
    name: "profile · name missing",
    event: "profile:name_missing",
    message: "Enter your name.",
    layout: "footer",
    input: true,
    cue: nameField,
    fix: (page) => nameField(page).fill("Alex"),
    open: async (page) => {
      await signedOut(page, {
        step: "profile",
        profile: { jobRole: "engineering", agents: ["codex"] },
      });
      await expect(button(page, "Add photo")).toBeEnabled();
    },
    trigger: (page) => nameField(page).press("Enter"),
  },
  {
    name: "profile · not saved",
    event: "profile:profile_save",
    message: "Couldn’t save your profile.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "save-profile")(),
    stays: {
      works: { saveProfile: "" },
      change: (page) => nameField(page).fill("Alex Levinson"),
    },
    open: async (page) => {
      await signedOut(page, {
        step: "profile",
        profile: {
          displayName: "Alex",
          jobRole: "engineering",
          agents: ["codex"],
        },
        saveProfile: "other",
      });
      await expect(button(page, "Choose setup")).toBeEnabled();
    },
    trigger: (page) => button(page, "Choose setup").click(),
  },
  {
    name: "setup · choice not saved",
    event: "setup:other",
    message: "Couldn’t save your choice.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "checkpoint")(),
    stays: {
      works: { checkpoint: "" },
      change: (page) =>
        page.getByRole("radio", { name: /Just for me/ }).click(),
    },
    open: async (page) => {
      await signedOut(page, { step: "setup", checkpoint: "other" });
      await page.getByRole("radio", { name: /With my team/ }).click();
    },
    trigger: (page) => button(page, "Choose projects").click(),
  },
  {
    name: "setup · invite not joined",
    event: "setup:join",
    message: "Couldn’t join acme-web.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "accept-invite")(),
    stays: {
      works: { accept: "" },
      change: (page) =>
        page.getByRole("radio", { name: /With my team/ }).click(),
    },
    open: async (page) => {
      await signedOut(page, {
        step: "setup",
        invites: invite(),
        accept: "other",
      });
      await expect(button(page, "Join acme-web")).toBeEnabled();
    },
    trigger: (page) => button(page, "Join acme-web").click(),
  },
  {
    name: "projects · not checked",
    event: "projects:other",
    message: "Couldn’t check your projects.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "review")(),
    stays: { works: { review: "" }, change: addFolder },
    open: async (page) => {
      await signedOut(page, {
        step: "select",
        draft: { projects: history, selected: [web.path] },
        discover: history,
        review: "other",
      });
      await expect(button(page, "Choose what to share")).toBeEnabled();
    },
    trigger: (page) => button(page, "Choose what to share").click(),
  },
  {
    name: "projects · folder not made",
    event: "projects:project_create",
    message: "A folder with that name is already there.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "create-folder")(),
    stays: {
      works: { create: "" },
      change: addFolder,
      again: (page) => button(page, "Create").click(),
    },
    open: async (page) => {
      await signedOut(page, { step: "empty", create: "exists" });
      await expect(button(page, "Create a project")).toBeEnabled();
    },
    trigger: async (page) => {
      await button(page, "Create a project").click();
      await page.getByRole("textbox", { name: "Name" }).fill("billing");
      await button(page, "Create").click();
    },
  },
  {
    name: "projects · still no access",
    event: "projects:folder_access",
    message: "Thencee still can’t read that folder.",
    layout: "footer",
    input: false,
    open: async (page) => {
      await signedOut(page, {
        step: "partial-access",
        draft: { reviewed: true, projects: blocked, selected: [] },
        pick: history[2].path,
        access: "other",
      });
      await expect(button(page, "Give access to acme-api")).toBeEnabled();
    },
    trigger: (page) => button(page, "Give access to acme-api").click(),
  },
  {
    name: "sharing · choices not saved",
    event: "sharing:other",
    message: "Couldn’t save your choices.",
    layout: "footer",
    input: false,
    open: async (page) => {
      await signedOut(page, {
        step: "sharing",
        draft: { setup: "team", projects: history, selected: [web.path] },
        checkpoint: "other",
      });
      await expect(
        page.getByRole("switch", { name: "Share sessions" }),
      ).toBeEnabled();
    },
    trigger: (page) =>
      page.getByRole("switch", { name: "Share sessions" }).click(),
  },
  {
    name: "agents · not connected",
    event: "agents:agent_connect",
    message: "Couldn’t connect Codex.",
    layout: "footer",
    input: false,
    calls: (page) => counter(page, "install_orka_plugin")(),
    open: (page) => later(page, "agents", { install: { codex: "problem" } }),
    trigger: (page) => button(page, "Connect Codex (local)").click(),
  },
  {
    name: "agents · setup prompt not copied",
    event: "agents:other",
    message: "Couldn’t copy the setup prompt.",
    layout: "footer",
    input: false,
    open: async (page) => {
      await later(page, "agents", { clipboard: false });
      await expect(button(page, "Set up Zed")).toBeVisible();
    },
    trigger: (page) => button(page, "Set up Zed").click(),
  },
  {
    name: "invite · incomplete email",
    event: "invite:invite_invalid_email",
    message: "sam@acme isn’t a full email address.",
    layout: "footer",
    input: true,
    cue: (page) =>
      page.locator(".ob-invite__chip").filter({ hasText: "sam@acme" }),
    fix: (page) => button(page, "Remove sam@acme").click(),
    open: (page) => later(page, "invite"),
    trigger: (page) => emails(page, "maya@acme.com, sam@acme,"),
  },
  {
    name: "invite · already invited",
    event: "invite:invite_already_invited",
    message: "kai@acme.com is already invited.",
    layout: "footer",
    input: true,
    cue: (page) => page.locator(".ob-invite__chip").filter({ hasText: "kai" }),
    fix: (page) => button(page, "Remove kai@acme.com").click(),
    open: (page) =>
      later(page, "invite", { team: { invited: ["kai@acme.com"] } }),
    trigger: (page) => emails(page, "kai@acme.com,"),
  },
  {
    name: "invite · not sent",
    event: "invite:invite_send",
    message: "Couldn’t send the invites.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "invite-send")(),
    open: async (page) => {
      await later(page, "invite", { team: { send: "fail" } });
      await emails(page, "maya@acme.com,");
      await expect(button(page, "Send invite")).toBeEnabled();
    },
    trigger: (page) => button(page, "Send invite").click(),
  },
  {
    name: "invite · link not copied",
    event: "invite:invite_copy",
    message: "Couldn’t copy. Select the link: thencee.example/join/one",
    layout: "footer",
    input: false,
    open: (page) =>
      later(page, "invite", {
        team: { link: "https://thencee.example/join/one" },
        clipboard: false,
      }),
    trigger: (page) => button(page, "Copy link").click(),
  },
  {
    name: "invite · link not made",
    event: "invite:invite_copy",
    message: "Couldn’t make the invite link.",
    layout: "footer",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "invite-link")(),
    open: (page) => later(page, "invite", { team: { link: null } }),
    trigger: (page) => button(page, "Copy link").click(),
  },
  {
    name: "join dialog · not joined",
    event: "join:join",
    message: "Couldn’t join acme-web.",
    layout: "dialog",
    input: false,
    action: true,
    calls: (page) => counter(page, "cloud_action", "join")(),
    open: async (page) => {
      await signedOut(page, {
        step: "select",
        draft: { reviewed: true, projects: history, selected: [web.path] },
        preview: preview(),
        join: "fail",
      });
      await expect(page.getByText("1 of 7 selected")).toBeVisible();
      await openLink(page, joinLink);
      await expect(button(page, "Join acme-web")).toBeVisible();
    },
    trigger: (page) => button(page, "Join acme-web").click(),
  },
  {
    name: "background sync modal · not turned on",
    event: "background_sync:background_on",
    message: "Couldn’t turn on background sync.",
    layout: "modal",
    input: false,
    action: true,
    calls: (page) => counter(page, "onboarding_command", "background")(),
    open: async (page) => {
      await signedOut(page, {
        plugins: { claude: "installed", codex: "installed" },
        background: "fail",
        home: { draft: {} },
      });
      await expect(page.getByRole("dialog")).toBeVisible();
    },
    trigger: (page) =>
      page.getByRole("dialog").getByRole("button", { name: "Turn on" }).click(),
  },
];

export const shown = async (page: Page, failure: Failure) => {
  await failure.open(page);
  await failure.trigger(page);
  await expect(toast(page).locator(".ob-toast__message")).toHaveText(
    failure.message,
  );
};
