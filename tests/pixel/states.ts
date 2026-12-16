import { existsSync, readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import type { Page } from "@playwright/test";
import {
  drawnAt,
  history,
  openLink,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "../ui/fixtures/onboarding-2.js";

/**
 * How to put the app in each designed state, keyed by the frame's name in
 * tests/pixel/frames.md, with the sample data the frame shows. Each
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

/** The list as drawn, which is not in order of recency; `reviewed` keeps it so. */
const listed = (names: string[], blocked?: string): SignedOutOptions => ({
  step: blocked ? "partial-access" : "select",
  draft: {
    reviewed: true,
    projects: history.map((project) =>
      project.name === blocked ? { ...project, readable: false } : project,
    ),
    selected: history
      .filter((project) => names.includes(project.name))
      .map((project) => project.path),
  },
});
function projects(
  options: SignedOutOptions,
  then: (page: Page) => Promise<unknown>,
): StateOpener {
  return async (page) => {
    await page.clock.setFixedTime(drawnAt);
    await signedOut(page, options);
    await heading(page, "Which projects do you want to add?");
    await then(page);
  };
}

const folder = (name: string) =>
  history.find((project) => project.name === name)!.path;
const on = (to: "private" | "team") => ({ on: true, to });
const off = (to: "private" | "team") => ({ on: false, to });
const usual = { session: on("private"), skill: on("team"), memory: on("team") };
const returning = {
  catalog: [
    { id: "acme-web", name: "acme-web", role: "owner" },
    { id: "acme-web-team", name: "acme-web team", role: "member" },
  ],
  matches: { [folder("acme-web")]: { suggestedId: "acme-web" } },
};
function sharing(
  draft: Record<string, unknown> = {},
  then: (page: Page) => Promise<unknown> = async () => {},
  title = "What should your team see?",
): StateOpener {
  return async (page) => {
    await signedOut(page, {
      step: "sharing",
      draft: {
        setup: "team",
        projects: history,
        selected: [folder("acme-web")],
        share: usual,
        ...draft,
      },
    });
    await heading(page, title);
    await then(page);
  };
}

function agents(
  step: "syncing" | "ready" | "offline" | "sync-error",
  then: (page: Page) => Promise<unknown> = async () => {},
  options: SignedOutOptions = {},
): StateOpener {
  return async (page) => {
    await signedOut(page, {
      step: step === "ready" ? "syncing" : step,
      draft: {
        setup: "team",
        at: "agents",
        reviewed: true,
        projects: history,
        selected: [folder("acme-web")],
        share: usual,
      },
      hosted: { connected: ["claude"] },
      ...options,
    });
    await heading(page, "Which agents should use your library?");
    await page.getByText("Connected", { exact: true }).first().waitFor();
    if (step === "ready") await setOnboarding(page, { job: { step } });
    await then(page);
  };
}
function connecting(
  options: SignedOutOptions = {},
  then: (page: Page) => Promise<unknown> = async () => {},
): StateOpener {
  return async (page) => {
    await signedOut(page, {
      step: "syncing",
      draft: {
        setup: "team",
        at: "agents",
        reviewed: true,
        projects: history,
        selected: [folder("acme-web")],
        share: usual,
      },
      ...options,
    });
    await heading(page, "Which agents should use your library?");
    await page
      .getByRole("button", { name: "Set up Cursor" })
      .or(page.getByText("Prompt copied"))
      .waitFor();
    await then(page);
  };
}
function prompting(
  options: SignedOutOptions = {},
  then: (page: Page) => Promise<unknown> = async () => {},
): StateOpener {
  return async (page) => {
    await page.clock.install();
    await signedOut(page, {
      step: "syncing",
      draft: {
        setup: "team",
        at: "prompt",
        reviewed: true,
        projects: history,
        selected: [folder("acme-web")],
        share: usual,
      },
      ...options,
    });
    await heading(page, "Want to see it work?");
    await then(page);
  };
}
function inviting(
  options: SignedOutOptions = {},
  then: (page: Page) => Promise<unknown> = async () => {},
): StateOpener {
  return async (page) => {
    const names = ["acme-web", "design-system", "mobile-app"];
    await signedOut(page, {
      step: "syncing",
      draft: {
        setup: "team",
        at: "invite",
        reviewed: true,
        projects: names.map((name) => ({
          ...history[0],
          name,
          path: folder(name),
          projectId: name,
        })),
        selected: names.map(folder),
        share: usual,
      },
      ...options,
    });
    await heading(page, "Who’s on your team?");
    if (options.team?.invited?.length)
      await page.getByRole("heading", { name: "Invited" }).waitFor();
    await then(page);
  };
}
const emails = (page: Page) => page.getByRole("textbox", { name: "Emails" });
const rest = (page: Page) =>
  page.evaluate(() => (document.activeElement as HTMLElement | null)?.blur());
const pair = ["maya@acme.com", "sam@acme.com"];
const trio = "maya@acme.com, sam@acme.com, lee@acme.com,";
const pill = (name: string) => (page: Page) =>
  page.getByRole("status").filter({ hasText: name }).waitFor();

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

/** Stands in where the exported photo is absent, so the state still has a photo. */
const plainPhoto =
  "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNkYPhfDwAChwGA60e6kgAAAABJRU5ErkJggg==";

/** The sample photo the Profile frames show; exported with the Figma references. */
function samplePhoto() {
  const path = fileURLToPath(
    new URL(
      "../../artifacts/onboarding-2/assets/m2/profile-avatar-you.png",
      import.meta.url,
    ),
  );
  return existsSync(path)
    ? `data:image/png;base64,${readFileSync(path).toString("base64")}`
    : plainPhoto;
}
const alex = () => ({
  displayName: "Alex Levinson",
  avatarData: samplePhoto(),
});
const ready = () => ({
  ...alex(),
  jobRole: "engineering",
  agents: ["claude-code", "codex"],
  company: "Acme Inc.",
});
const profile = async (page: Page) => {
  await heading(page, "Who are you?");
  await page
    .getByRole("button", { name: /^(Add|Change) photo$/ })
    .and(page.locator(":enabled"))
    .waitFor();
};
const setup = (page: Page) => heading(page, "How will you use Thencee?");
const invites = [
  {
    projectId: "p-acme",
    projectName: "acme-web",
    inviterName: "Maya",
    members: 4,
  },
  {
    projectId: "p-design",
    projectName: "design-system",
    inviterName: "Sam",
    members: 6,
  },
];

function home(
  options: SignedOutOptions = {},
  then: (page: Page) => Promise<unknown> = async () => {},
): StateOpener {
  return async (page) => {
    await page.clock.setFixedTime(drawnAt);
    await signedOut(page, {
      plugins: { claude: "installed", codex: "installed" },
      ...options,
      home: {
        ...options.home,
        draft: { backgroundAsked: true, ...options.home?.draft },
      },
    });
    await page.locator(".ob-home__progress").getByText(/of \d/).waitFor();
    await page.locator('[data-step="agent"] img').waitFor();
    await then(page);
  };
}
const nothing = {
  session: off("private"),
  skill: off("team"),
  memory: off("team"),
};
const backgroundModal =
  (name = "Always have the latest from your team?") =>
  async (page: Page) => {
    await page.getByRole("dialog", { name }).waitFor();
    await rest(page);
  };
function asking(
  options: SignedOutOptions = {},
  then: (page: Page) => Promise<unknown> = backgroundModal(),
): StateOpener {
  return home(
    {
      ...options,
      home: {
        ...options.home,
        draft: { backgroundAsked: false, ...options.home?.draft },
      },
    },
    then,
  );
}
const turnOn = async (page: Page) => {
  await backgroundModal()(page);
  await page.getByRole("button", { name: "Turn on", exact: true }).click();
  await page.mouse.move(0, 0);
};
const joinLink = `orka://join/${"8f2c".repeat(12)}`;
const maya = {
  status: "available",
  projectName: "acme-web",
  expiresAt: "2026-12-16T12:00:00Z",
  invitedBy: "Maya",
  teammates: 4,
};
const joining = (
  options: SignedOutOptions,
  then: (page: Page) => Promise<unknown>,
) =>
  projects({ ...listed(["acme-web"]), ...options }, async (page) => {
    await openLink(page, joinLink);
    await then(page);
    await rest(page);
  });

export const states: Record<string, StateOpener> = {
  "09 Welcome": async (page) => {
    await signedOut(page, {
      step: "syncing",
      draft: {
        setup: "team",
        at: "welcome",
        reviewed: true,
        projects: history,
        selected: [folder("acme-web")],
        share: usual,
      },
    });
    await page
      .getByRole("heading", { name: "Welcome to Thencee", level: 1 })
      .waitFor();
    await rest(page);
  },
  "10 Home · First run": home(),
  "10 Home · Sharing off": home({
    home: {
      sharing: { session: false, skill: false, memory: false, plan: false },
      draft: { share: nothing },
    },
  }),
  "10 Home · Sync · 01 Syncing": home({ home: { draft: { step: "syncing" } } }),
  "10 Home · Sync · 02 Needs attention": home({
    home: { draft: { step: "sync-error" } },
  }),
  "11 Background sync · 01 Ask": asking(),
  "11 Background sync · 02 Turning on": asking(
    { background: "pending" },
    async (page) => {
      await turnOn(page);
      await page.getByRole("button", { name: "Turning on…" }).waitFor();
    },
  ),
  "11 Background sync · 03 Allow in System Settings": asking(
    { background: "login-item" },
    async (page) => {
      await turnOn(page);
      await page
        .getByRole("dialog", { name: "Allow Thencee in System Settings" })
        .waitFor();
      await rest(page);
    },
  ),
  "11 Background sync · 04 Couldn’t turn on": asking(
    { background: "fail" },
    async (page) => {
      await turnOn(page);
      await page.getByText("Couldn’t turn on background sync.").waitFor();
      await rest(page);
    },
  ),
  "11 Background sync · 05 Turned on": asking(
    { background: "on" },
    async (page) => {
      await turnOn(page);
      await page.getByText("Background sync is on.").waitFor();
      await page.locator('[data-step="background"] img').waitFor();
    },
  ),
  "11 Background sync · 06 Just for me": asking(
    { home: { draft: { setup: "solo" } } },
    backgroundModal("Always have the latest in every agent?"),
  ),
  "Join link · 01 Join dialog over a step": joining({ preview: maya }, (page) =>
    page.getByRole("dialog", { name: "Join acme-web?" }).waitFor(),
  ),
  "Join link · 02 Joining": joining(
    { preview: maya, join: "pending" },
    async (page) => {
      await page.getByRole("button", { name: "Join acme-web" }).click();
      await page.getByRole("button", { name: "Joining" }).waitFor();
      await page.mouse.move(0, 0);
    },
  ),
  "Join link · 03 Invite expired": joining(
    { preview: { status: "unavailable", invitedBy: "Maya" } },
    (page) =>
      page.getByRole("dialog", { name: "This invite has expired" }).waitFor(),
  ),
  "02 Profile · 01 Empty": signIn({ step: "profile" }, profile),
  "02 Profile · 02 Name prefilled": signIn(
    { step: "profile", profile: alex() },
    async (page) => {
      await profile(page);
      await page.getByRole("button", { name: "Change photo" }).waitFor();
    },
  ),
  "02 Profile · 03 Ready": signIn(
    { step: "profile", profile: ready() },
    async (page) => {
      await profile(page);
      await page
        .getByRole("button", { name: "Developer", pressed: true })
        .waitFor();
    },
  ),
  "02 Profile · 04 Name missing": signIn(
    { step: "profile", profile: ready() },
    async (page) => {
      await profile(page);
      await page.getByRole("textbox", { name: "Name" }).fill("");
      await page.getByRole("textbox", { name: "Name" }).press("Enter");
      await page.getByRole("alert").getByText("Enter your name.").waitFor();
      await page.getByRole("heading").click();
    },
  ),
  "02 Profile · 05 Couldn’t save": signIn(
    { step: "profile", profile: ready(), saveProfile: "other" },
    async (page) => {
      await profile(page);
      await page.getByRole("button", { name: "Choose setup" }).click();
      await page
        .getByRole("alert")
        .getByText("Couldn’t save your profile.")
        .waitFor();
      await page.getByRole("heading").click();
    },
  ),
  "02 Profile · 06 Server needs an update": signIn(
    { step: "profile", profile: { ...ready(), agentsSupported: false } },
    async (page) => {
      await profile(page);
      await page.getByText("This server needs an update").waitFor();
    },
  ),
  "03 Setup choice · 01 Nothing chosen": signIn(
    { step: "setup" },
    async (page) => {
      await setup(page);
      await page.getByRole("radio", { name: /With my team/ }).waitFor();
    },
  ),
  "03 Setup choice · 02 With my team": signIn(
    { step: "setup" },
    async (page) => {
      await setup(page);
      await page.getByRole("radio", { name: /With my team/ }).click();
      await page.getByRole("heading").click();
    },
  ),
  "03 Setup choice · 03 Just for me": signIn(
    { step: "setup" },
    async (page) => {
      await setup(page);
      await page.getByRole("radio", { name: /Just for me/ }).click();
      await page.getByRole("heading").click();
    },
  ),
  "03 Setup choice · 04 Invites found": signIn(
    { step: "setup", invites },
    async (page) => {
      await heading(page, "Where do you want to start?");
      await page.getByRole("button", { name: "Join acme-web" }).waitFor();
    },
  ),
  "04 Pick a project · 01 Detect": projects({ step: "discover" }, (page) =>
    page.getByRole("button", { name: "Find projects" }).waitFor(),
  ),
  "04 Pick a project · 02 Finding projects": projects(
    { step: "discover", discover: "pending" },
    async (page) => {
      await page.getByRole("button", { name: "Find projects" }).click();
      await heading(page, "Finding your projects");
    },
  ),
  "04 Pick a project · 03 None selected": projects(listed([]), (page) =>
    page.getByText("0 of 7 selected").waitFor(),
  ),
  "04 Pick a project · 04 Some selected": projects(
    listed(["acme-web"]),
    (page) => page.getByText("1 of 7 selected").waitFor(),
  ),
  "04 Pick a project · 05 All selected": projects(
    listed(history.map((row) => row.name)),
    (page) => page.getByText("7 of 7 selected").waitFor(),
  ),
  "04 Pick a project · 06 Some need access": projects(
    listed(["acme-web"], "acme-api"),
    (page) => page.getByRole("button", { name: /Give access/ }).waitFor(),
  ),
  "04 Pick a project · 07 Nothing found": projects({ step: "empty" }, (page) =>
    heading(page, "No projects found"),
  ),
  "04 Pick a project · 08 Can’t read history": projects(
    { step: "access-error" },
    (page) => heading(page, "Can’t read your coding history"),
  ),
  "04 Pick a project · 09 Folder needs access": projects(
    { step: "access-error", draft: { folder: "/Users/alex/Documents/notes" } },
    (page) => heading(page, "This folder needs access"),
  ),
  "04 Pick a project · 10 Create a project · folder sheet": projects(
    { step: "empty" },
    async (page) => {
      await page.getByRole("button", { name: "Create a project" }).click();
      await page.getByRole("dialog", { name: "Create a project" }).waitFor();
      await page.getByRole("button", { name: "Where Developer" }).waitFor();
      await page.mouse.move(0, 0);
      await page.evaluate(() =>
        (document.activeElement as HTMLElement | null)?.blur(),
      );
    },
  ),
  "04 Pick a project · 11 Project created": projects(
    {
      step: "select",
      draft: {
        reviewed: true,
        projects: [
          {
            path: "/Users/alex/Developer/my-project",
            displayPath: "~/Developer/my-project",
            name: "my-project",
            sources: [],
            created: true,
            folderPick: true,
          },
        ],
        selected: ["/Users/alex/Developer/my-project"],
      },
    },
    (page) => page.getByText("1 of 1 selected").waitFor(),
  ),
  "05 Select what to share · 01 Default": sharing(),
  "05 Select what to share · 02 One type off": sharing({
    share: { ...usual, session: off("private") },
  }),
  "05 Select what to share · 03 Nothing shared": sharing(
    {
      share: {
        session: off("private"),
        skill: off("team"),
        memory: off("team"),
      },
    },
    (page) => page.getByText("Sharing is off").waitFor(),
  ),
  "05 Select what to share · 04 All team shared": sharing({
    share: { ...usual, session: on("team") },
  }),
  "05 Select what to share · 05 All private cloud": sharing({
    share: {
      session: on("private"),
      skill: on("private"),
      memory: on("private"),
    },
  }),
  "06 Connect agents · 01 None connected": connecting(),
  "06 Connect agents · 02 Waiting for browser": connecting({}, async (page) => {
    await page.getByRole("button", { name: "Connect Codex (hosted)" }).click();
    await pill("Waiting for browser")(page);
  }),
  "06 Connect agents · 03 Connected": connecting(
    { hosted: { connected: ["claude"] } },
    pill("Connected"),
  ),
  "06 Connect agents · 04 Couldn’t connect": connecting(
    { hosted: { connected: ["claude"] }, install: { codex: "problem" } },
    async (page) => {
      await page.getByRole("button", { name: "Connect Codex (local)" }).click();
      await page.getByText("Couldn’t connect Codex.").waitFor();
    },
  ),
  "06 Connect agents · 05 All connected": connecting(
    {
      hosted: { connected: ["claude", "codex"] },
      plugins: { claude: "installed", codex: "installed" },
    },
    (page) => page.getByText("Connected", { exact: true }).nth(3).waitFor(),
  ),
  "06 Connect agents · 06 Setup prompt copied": connecting(
    { hosted: { connected: ["claude"] } },
    async (page) => {
      await page.getByRole("button", { name: "Set up Cursor" }).click();
      await page.getByText("Prompt copied", { exact: true }).waitFor();
    },
  ),
  "06 Connect agents · 07 Hosted not available": connecting(
    { hosted: { offered: [] } },
    (page) => page.getByText("Not on this server").first().waitFor(),
  ),
  "07 Try a prompt · 01 Waiting": prompting({}, pill("Waiting for your agent")),
  "07 Try a prompt · 02 Prompt copied": prompting({}, async (page) => {
    await page.getByRole("button", { name: "Copy prompt 1" }).click();
    await pill("Copied")(page);
  }),
  "07 Try a prompt · 03 Agent connected": prompting(
    { activity: { call: true, read: true } },
    pill("Agent connected"),
  ),
  "07 Try a prompt · 04 No call yet": prompting({}, async (page) => {
    await pill("Waiting for your agent")(page);
    await page.clock.fastForward(61_000);
    await pill("No call yet")(page);
  }),
  "07 Try a prompt · 05 Agent sign-in expired": prompting(
    { hosted: { expired: ["claude"] } },
    pill("Agent sign-in expired"),
  ),
  "08 Invite team · 01 Empty · focused": inviting(),
  "08 Invite team · 02 Typing": inviting({}, (page) =>
    emails(page).fill("maya@acme"),
  ),
  "08 Invite team · 03 One email": inviting({}, (page) =>
    emails(page).fill("maya@acme.com,"),
  ),
  "08 Invite team · 04 Several emails": inviting({}, (page) =>
    emails(page).fill(trio),
  ),
  "08 Invite team · 05 Invalid email": inviting({}, async (page) => {
    await emails(page).fill("maya@acme.com, sam@acme,");
    await page.getByText("sam@acme isn’t a full email address.").waitFor();
  }),
  "08 Invite team · 06 Already invited": inviting(
    { team: { invited: pair } },
    async (page) => {
      await emails(page).fill("maya@acme.com, lee@acme.com,");
      await page.getByText("maya@acme.com is already invited.").waitFor();
    },
  ),
  "08 Invite team · 07 Sending": inviting(
    { team: { send: "pending" } },
    async (page) => {
      await emails(page).fill(trio);
      await page.getByRole("button", { name: "Send 3 invites" }).click();
      await page.getByText("Sending", { exact: true }).waitFor();
    },
  ),
  "08 Invite team · 08 Invited": inviting({ team: { invited: pair } }, rest),
  "08 Invite team · 09 Several invited": inviting(
    {
      team: {
        invited: [
          "kai@acme.com",
          "noor@acme.com",
          "priya@acme.com",
          "lee@acme.com",
          ...pair,
        ],
      },
    },
    rest,
  ),
  "08 Invite team · 10 Couldn’t send": inviting(
    { team: { send: "fail" } },
    async (page) => {
      await emails(page).fill(trio);
      await page.getByRole("button", { name: "Send 3 invites" }).click();
      await page.getByText("Couldn’t send the invites.").waitFor();
      await rest(page);
    },
  ),
  "08 Invite team · 11 Project selector open": inviting(
    { team: { invited: pair } },
    async (page) => {
      await page
        .getByRole("button", { name: "Invite to all projects" })
        .click();
      await page.getByRole("menu").waitFor();
      await rest(page);
    },
  ),
  "08 Invite team · 12 One project": inviting(
    {
      team: {
        invited: pair.map((email) => ({
          email,
          projectIds: ["design-system"],
        })),
      },
    },
    async (page) => {
      await page
        .getByRole("button", { name: "Invite to all projects" })
        .click();
      await page.getByRole("menuitemradio", { name: "acme-web" }).click();
      await emails(page).fill("maya@acme.com,");
    },
  ),
  "08 Invite team · 13 Link copied": inviting(
    { team: { invited: pair } },
    async (page) => {
      await page.getByRole("button", { name: "Copy link" }).click();
      await page.getByText("Link copied").waitFor();
      await rest(page);
    },
  ),
  "08 Invite team · 14 Couldn’t copy": inviting(
    {
      team: { invited: pair, link: "https://thencee.com/j/8fK2…" },
      clipboard: false,
    },
    async (page) => {
      await page.getByRole("button", { name: "Copy link" }).click();
      await page.getByText("Couldn’t copy.").waitFor();
      await rest(page);
    },
  ),
  "08 Invite team · 15 Link only": inviting(
    {
      team: {
        email: false,
        link: "https://thencee.app/join?code=x7Kp2mQ4v9",
      },
    },
    (page) => page.getByText("https://thencee.app/join").waitFor(),
  ),
  "06 Connect agents · Sync · 01 Syncing": agents("syncing", pill("Syncing")),
  "06 Connect agents · Sync · 02 Synced": agents("ready", pill("Synced")),
  "06 Connect agents · Sync · 03 Offline": agents("offline", pill("Offline")),
  "06 Connect agents · Sync · 04 Needs attention": agents(
    "sync-error",
    pill("Needs attention"),
  ),
  "05 Select what to share · 06 Set per project": sharing(
    {
      selected: [folder("acme-web"), folder("acme-api")],
      projects: history.filter(({ name }) => name.startsWith("acme-")),
      reviewed: true,
      perProject: true,
      shareEach: {
        [folder("acme-web")]: usual,
        [folder("acme-api")]: {
          session: off("private"),
          skill: on("private"),
          memory: on("team"),
        },
      },
    },
    (page) =>
      page.getByRole("button", { name: "Same for all projects" }).waitFor(),
  ),
  "05 Select what to share · 07 Matched automatically": sharing(
    { ...returning, choices: { [folder("acme-web")]: "acme-web" } },
    (page) => page.getByText("Goes to").waitFor(),
  ),
  "05 Select what to share · 08 Change project": sharing(
    { ...returning, choices: { [folder("acme-web")]: "acme-web" } },
    async (page) => {
      await page.getByRole("button", { name: /goes to/ }).click();
      await page.getByRole("menu").waitFor();
      await page.mouse.move(700, 700);
    },
  ),
  "05 Select what to share · 09 Separate project": sharing(
    { ...returning, choices: { [folder("acme-web")]: "new" } },
    (page) => page.getByText("New project").waitFor(),
  ),
  "05 Select what to share · 10 Just for me": sharing(
    { setup: "solo", share: undefined },
    async () => {},
    "What should Thencee sync?",
  ),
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
