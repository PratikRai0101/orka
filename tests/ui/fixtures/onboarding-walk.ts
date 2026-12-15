import { expect, type Page } from "@playwright/test";
import {
  history,
  onboardingCalls,
  savedDraft,
  setOnboarding,
  signedOut,
  type OnboardingWindow,
  type SignedOutOptions,
} from "./onboarding-2.js";

/** Values typed along a walk, distinctive enough to spot in any payload. */
export const person = {
  email: "zephyrine.quill@lanternworks.test",
  name: "Zephyrine Quillfeather",
  company: "Lanternworks Cooperative",
  code: "482913",
  server: "https://thencee.lanternworks.test",
};
export const teammates = [
  "marisol.vane@lanternworks.test",
  "odette.brack@lanternworks.test",
  "tobiah.reed@lanternworks.test",
];
export const picked = ["acme-web", "design-system"];
export const made = "ledger-notes";
const madePath = `/Users/alex/Developer/${made}`;
export const invite = {
  projectId: "acme-web",
  projectName: "acme-web",
  inviterName: "Maya",
  members: 4,
};

export const titles = {
  signIn: "Sign in to Thencee",
  code: "Check your inbox",
  server: "Connect to your server",
  profile: "Who are you?",
  setup: "How will you use Thencee?",
  invited: "Where do you want to start?",
  projects: "Which projects do you want to add?",
  sharing: "What should your team see?",
  soloSharing: "What should Thencee sync?",
  agents: "Which agents should use your library?",
  prompt: "Want to see it work?",
  invite: "Who’s on your team?",
  welcome: "Welcome to Thencee",
  modal: "Always have the latest from your team?",
  soloModal: "Always have the latest in every agent?",
};

export type Screen =
  | "sign_in"
  | "profile"
  | "setup"
  | "projects"
  | "sharing"
  | "agents"
  | "prompt"
  | "invite"
  | "welcome"
  | "home"
  | "background_sync";

export interface Path {
  setup: "team" | "solo" | "invited";
  project?: "scanned" | "created";
  agents: "connect" | "skip";
  prompt?: "continue" | "later";
  background: "on" | "not now";
  server?: "self-hosted";
}

export const paths: Record<"team" | "solo" | "invited", Path> = {
  team: {
    setup: "team",
    project: "scanned",
    agents: "connect",
    prompt: "continue",
    background: "on",
  },
  solo: {
    setup: "solo",
    project: "created",
    agents: "connect",
    prompt: "continue",
    background: "not now",
  },
  invited: {
    setup: "invited",
    agents: "connect",
    prompt: "continue",
    background: "not now",
  },
};

export const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, exact: true });
export const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
export const chip = (page: Page, group: string, name: string) =>
  page
    .getByRole("group", { name: group })
    .getByRole("button", { name, exact: true });
export const agentRow = (page: Page, name: string, tag: string) =>
  page
    .locator(".ob-agents__list > li")
    .filter({ hasText: name })
    .filter({ hasText: tag })
    .first();
export const checklist = (page: Page) =>
  page.getByRole("region", {
    name: "Finish setting up Thencee",
    includeHidden: true,
  });
export const actions = async (page: Page, action: string) =>
  (await onboardingCalls(page, "onboarding_command"))
    .filter((args) => args.action === action)
    .map((args) => args.input as Record<string, unknown>);
export const usage = async (page: Page) =>
  (await onboardingCalls(page, "record_desktop_usage")).flatMap(
    (args) => args.events as string[],
  );

/** Every button, link and other control the screen offers, by role and name. */
export const controls = async (page: Page) =>
  [
    ...(await page.locator("body").ariaSnapshot()).matchAll(
      /- (button|link|radio|checkbox|switch|menuitem\w*) "((?:[^"\\]|\\.)*)"/g,
    ),
  ].map(([, role, name]) => `${role} ${name}`);

/** A project the server lists once sync or a join has made it; onboarding itself never reads the list. */
const listed = (name: string, path: string) => ({
  id: name,
  name,
  path,
  role: "owner",
  sources: path
    ? [
        {
          id: "desktop",
          name,
          path,
          folderState: "connected",
          gitRepository: false,
          repository: null,
        },
      ]
    : [],
  sharing: { session: true, skill: true, memory: true, plan: false },
});

export function walkOptions(path: Path): SignedOutOptions {
  const base: SignedOutOptions = {
    keep: true,
    selfHosted: path.server === "self-hosted" || undefined,
    background: path.background === "on" ? "on" : undefined,
  };
  if (path.setup === "invited")
    return {
      ...base,
      invites: [invite],
      catalog: [listed(invite.projectId, "")],
    };
  if (path.project === "created") {
    const row = {
      path: madePath,
      displayPath: madePath,
      name: made,
      sources: [],
      readable: true,
      folderPick: true,
      created: true,
    };
    return {
      ...base,
      discover: [],
      sync: {
        step: "ready",
        projects: [{ ...row, projectId: made, status: "synced" }],
      },
      catalog: [listed(made, madePath)],
    };
  }
  return {
    ...base,
    discover: history,
    sync: {
      step: "ready",
      projects: history.map((row) =>
        picked.includes(row.name)
          ? { ...row, projectId: row.name, status: "synced" }
          : row,
      ),
    },
    catalog: history
      .filter((row) => picked.includes(row.name))
      .map((row) => listed(row.name, row.path)),
  };
}

export async function start(
  page: Page,
  path: Path,
  more: SignedOutOptions = {},
) {
  if (path.prompt === "later") await page.clock.install();
  await signedOut(page, { ...walkOptions(path), ...more });
}

/** Quits and reopens the app: the same server and Mac, with the draft as the app last saved it. */
export async function reopen(page: Page) {
  const draft = await savedDraft(page);
  const options = await page.evaluate(
    () => (window as unknown as OnboardingWindow).onboarding2.options,
  );
  await signedOut(page, {
    ...options,
    keep: true,
    step: (draft?.step ?? "profile") as SignedOutOptions["step"],
  });
}

type Visit = (screen: Screen) => Promise<void>;

export async function signIn(page: Page, path: Path, visit?: Visit) {
  await expect(heading(page, titles.signIn)).toBeVisible();
  await visit?.("sign_in");
  if (path.server === "self-hosted") {
    await button(page, titles.server).click();
    await expect(heading(page, titles.server)).toBeVisible();
    await visit?.("sign_in");
    await page
      .getByRole("textbox", { name: "Server address" })
      .fill(person.server);
    await button(page, "Connect server").click();
    await expect(heading(page, titles.signIn)).toBeVisible();
  }
  await page.getByRole("textbox", { name: "Email" }).fill(person.email);
  await button(page, "Continue with email").click();
  await expect(heading(page, titles.code)).toBeVisible();
  await visit?.("sign_in");
  await page.keyboard.type(person.code);
}

export async function fillProfile(page: Page) {
  await expect(page.getByRole("button", { name: "Add photo" })).toBeEnabled();
  await page.getByRole("textbox", { name: "Name" }).fill(person.name);
  await chip(page, "Role", "Developer").click();
  await chip(page, "Agents you use", "Claude Code").click();
  await chip(page, "Agents you use", "Codex").click();
  await page.getByRole("textbox", { name: "Company" }).fill(person.company);
}

/** Saves the profile; the server then answers with it, as a real one does. */
export async function saveProfile(page: Page) {
  await button(page, "Choose setup").click();
  await expect(heading(page, titles.profile)).toHaveCount(0);
  const saved = (await actions(page, "save-profile")).at(-1)!;
  await setOnboarding(page, { profile: saved });
}

export async function pickProjects(page: Page) {
  await button(page, "Find projects").click();
  for (const name of picked)
    await page.getByRole("checkbox", { name: new RegExp(name) }).check();
  await expect(page.getByText(`${picked.length} of 7 selected`)).toBeVisible();
}

export async function createProject(page: Page) {
  await button(page, "Find projects").click();
  await expect(heading(page, "No projects found")).toBeVisible();
  await page
    .locator(".ob-projects__state")
    .getByRole("button", { name: "Create a project" })
    .click();
  const dialog = page.getByRole("dialog", { name: "Create a project" });
  await dialog.getByRole("textbox", { name: "Name" }).fill(made);
  await dialog.getByRole("button", { name: "Create", exact: true }).click();
  await expect(page.getByText("1 of 1 selected")).toBeVisible();
}

/** Connects Claude Code on this Mac; the plugin check then reports it installed, as it does after an install. */
export async function connectClaude(page: Page) {
  await button(page, "Connect Claude Code (local)").click();
  await expect(agentRow(page, "Claude Code", "Local")).toContainText(
    "Connected",
  );
  await setOnboarding(page, { plugins: { claude: "installed" } });
}

/** Invites the teammates; the server then lists them, as a real one does. */
export async function inviteTeammates(page: Page) {
  await page
    .getByRole("textbox", { name: "Emails" })
    .fill(`${teammates.join(", ")},`);
  await button(page, `Send ${teammates.length} invites`).click();
  await expect(page.locator(".ob-invited__email")).toHaveText(teammates);
  await setOnboarding(page, { team: { invited: teammates } });
}

/** Walks a new account from the sign-in screen to the background sync modal on Home, pressing the real buttons. */
export async function walk(page: Page, path: Path, visit?: Visit) {
  const arrive = async (screen: Screen, title: string) => {
    await expect(heading(page, title)).toBeVisible();
    await visit?.(screen);
  };
  await signIn(page, path, visit);

  await arrive("profile", titles.profile);
  await fillProfile(page);
  await saveProfile(page);

  if (path.setup === "invited") {
    await arrive("setup", titles.invited);
    await button(page, `Join ${invite.projectName}`).click();
  } else {
    await arrive("setup", titles.setup);
    await page
      .getByRole("radio", {
        name: path.setup === "team" ? /With my team/ : /Just for me/,
      })
      .click();
    await button(page, "Choose projects").click();

    await arrive("projects", titles.projects);
    if (path.project === "created") await createProject(page);
    else await pickProjects(page);
    await visit?.("projects");
    await button(page, "Choose what to share").click();

    await arrive(
      "sharing",
      path.setup === "solo" ? titles.soloSharing : titles.sharing,
    );
    await button(page, "Connect agents").click();
  }

  await arrive("agents", titles.agents);
  if (path.agents === "skip") await button(page, "Skip").click();
  else {
    await connectClaude(page);
    await button(page, "Try a prompt").click();

    await arrive("prompt", titles.prompt);
    await page.getByRole("button", { name: "Copy prompt 1" }).click();
    if (path.prompt === "later") {
      await page.clock.fastForward(65_000);
      await expect(button(page, "Do this later")).toBeVisible();
      await visit?.("prompt");
      await button(page, "Do this later").click();
    } else
      await button(
        page,
        path.setup === "team" ? "Invite team" : "Finish setup",
      ).click();
  }

  if (path.setup === "team") {
    await arrive("invite", titles.invite);
    await inviteTeammates(page);
    await button(page, "Copy link").click();
    await expect(page.getByText("Link copied")).toBeVisible();
    await button(page, "Finish setup").click();
  }

  await arrive("welcome", titles.welcome);
  await button(page, "Open Thencee").click();

  await expect(checklist(page)).toBeVisible();
  await visit?.("home");
  const modal = page.getByRole("dialog", {
    name: path.setup === "solo" ? titles.soloModal : titles.modal,
  });
  await expect(modal).toBeVisible();
  await visit?.("background_sync");
  if (path.background === "on") {
    await modal.getByRole("button", { name: "Turn on" }).click();
    await expect(page.locator(".ob-home-toast")).toHaveText(
      "Background sync is on.",
    );
  } else await modal.getByRole("button", { name: "Not now" }).click();
  await expect(modal).toHaveCount(0);
  await expect(checklist(page)).toBeVisible();
}
