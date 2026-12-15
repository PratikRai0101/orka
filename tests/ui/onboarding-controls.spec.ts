import { readFileSync } from "node:fs";
import {
  drawnAt,
  history,
  onboardingCalls,
  openLink,
  setOnboarding,
  signedOut,
  type SignedOutOptions,
} from "./fixtures/onboarding-2.js";
import {
  emailField,
  failures,
  finishSignIn,
} from "./fixtures/onboarding-failures.js";
import { expect, test, type Page } from "./support/test.js";

test.use({ viewport: { width: 1160, height: 800 } });

const catalogue = Object.fromEntries(
  readFileSync("apps/mac/src-tauri/src/product-events.txt", "utf8")
    .split("\n")
    .map((row) => row.trim().split(/\s+/))
    .filter(([origin, name]) => origin === "desktop" && name)
    .map(([, name, ...dimensions]) => [
      name,
      Object.fromEntries(
        dimensions.map((dimension) => {
          const [key, values] = dimension.split("=");
          return [key, values.split(",")];
        }),
      ),
    ]),
) as Record<string, Record<string, string[]>>;
const listed = (event: string) => {
  const [name, ...parts] = event.split(":");
  const dimensions = Object.values(catalogue[name] ?? {});
  return (
    dimensions.length === parts.length &&
    dimensions.every((values, index) => values.includes(parts[index]))
  );
};

const used = (step: string, control: string, detail = "none") =>
  `onboarding_control_used:${step}:${control}:${detail}`;
const usage = async (page: Page) =>
  (await onboardingCalls(page, "record_desktop_usage")).flatMap(
    (args) => args.events as string[],
  );
const missing = (sent: string[], expected: string[]) => {
  const left = [...sent];
  return expected.filter((event) => {
    const at = left.indexOf(event);
    if (at >= 0) left.splice(at, 1);
    return at < 0;
  });
};
const arrives = async (page: Page, expected: string[]) =>
  expect
    .poll(async () => missing(await usage(page), expected), {
      timeout: 10_000,
    })
    .toEqual([]);

const button = (page: Page, name: string) =>
  page.getByRole("button", { name, exact: true });
const heading = (page: Page, name: string) =>
  page.getByRole("heading", { name, level: 1 });
const chip = (page: Page, group: string, name: string) =>
  page
    .getByRole("group", { name: group })
    .getByRole("button", { name, exact: true });
const dialog = (page: Page) => page.getByRole("dialog");
const homeStep = (page: Page, title: string) =>
  page
    .getByRole("region", { name: "Finish setting up Thencee" })
    .locator(".ob-home__step")
    .filter({ hasText: title });
const toastAction = (page: Page) =>
  page.locator(".ob-toast").getByRole("button", { name: "Try again" });

const web = history.find(({ name }) => name === "acme-web")!;
const api = history.find(({ name }) => name === "acme-api")!;
const chosen = history
  .filter(({ name }) =>
    ["acme-web", "design-system", "mobile-app"].includes(name),
  )
  .map((project) => ({ ...project, projectId: project.name }));
const synced = (
  at: "agents" | "prompt" | "invite" | "welcome",
  options: SignedOutOptions = {},
): SignedOutOptions => ({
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
const invites = ["acme-web", "design-system", "mobile-app"].map(
  (projectName, index) => ({
    projectId: `${index + 1}1111111-1111-4111-8111-111111111111`,
    projectName,
    inviterName: "Maya",
    members: 4,
  }),
);
const preview = {
  status: "available",
  projectName: "acme-web",
  invitedBy: "Maya",
  teammates: 4,
};
const joinLink = `orka://join/${"8f2c".repeat(12)}`;
const elsewhere = `orka://join/${"a".repeat(48)}?server=https%3A%2F%2Fprivate.example.test`;
const notes = {
  path: "/Users/alex/Documents/notes",
  displayPath: "~/Documents/notes",
  name: "notes",
  sources: [],
};
const blocked = history.map((row) =>
  row === history[2] ? { ...row, readable: false } : row,
);
const sharing: SignedOutOptions = {
  step: "sharing",
  draft: {
    setup: "team",
    projects: history,
    selected: [web.path, api.path],
    catalog: [{ id: "p-web", name: "acme-web", role: "owner" }],
    matches: { [web.path]: { suggestedId: "p-web" } },
    choices: { [web.path]: "p-web", [api.path]: "new" },
  },
};
const home = (more: SignedOutOptions = {}, draft = {}): SignedOutOptions => ({
  plugins: { claude: "installed", codex: "installed" },
  ...more,
  home: { ...more.home, draft: { backgroundAsked: true, ...draft } },
});
const team = "Always have the latest from your team?";

type Act = (page: Page) => Promise<unknown>;
interface Walk {
  name: string;
  options: SignedOutOptions;
  clock?: boolean;
  ready: Act;
  steps: [Act, ...string[]][];
  signIn?: Act;
}

const signInWalks: Walk[] = [
  {
    name: "Sign in · legal links, GitHub and the emailed code",
    options: {},
    ready: (page) => expect(button(page, "Continue with GitHub")).toBeEnabled(),
    steps: [
      [
        (page) => page.getByRole("link", { name: "Terms" }).click(),
        used("sign_in", "terms"),
      ],
      [
        (page) => page.getByRole("link", { name: "Privacy Policy" }).click(),
        used("sign_in", "privacy"),
      ],
      [
        async (page) => {
          await button(page, "Continue with GitHub").click();
          await expect(heading(page, "Finish in your browser")).toBeVisible();
        },
        used("sign_in", "github"),
      ],
      [
        (page) => button(page, "Reopen GitHub").click(),
        used("sign_in", "github"),
      ],
      [
        async (page) => {
          await button(page, "Back").click();
          await expect(heading(page, "Sign in to Thencee")).toBeVisible();
        },
        used("sign_in", "back"),
      ],
      [
        async (page) => {
          await emailField(page).fill("maya@acme.dev");
          await button(page, "Continue with email").click();
          await expect(heading(page, "Check your inbox")).toBeVisible();
        },
        used("sign_in", "email_continue"),
      ],
      [
        (page) => button(page, "Resend code").click(),
        used("sign_in", "resend_code"),
      ],
      [
        async (page) => {
          await button(page, "Use a different email").click();
          await expect(heading(page, "Sign in to Thencee")).toBeVisible();
        },
        used("sign_in", "change_email"),
      ],
    ],
    signIn: finishSignIn,
  },
  {
    name: "Sign in · the server screen",
    options: {},
    ready: (page) => expect(button(page, "Continue with GitHub")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Connect to your server").click();
          await expect(heading(page, "Connect to your server")).toBeVisible();
        },
        used("sign_in", "connect_server"),
      ],
      [
        async (page) => {
          await page
            .getByRole("textbox", { name: "Server address" })
            .fill("https//invalid");
          await button(page, "Connect server").click();
        },
        used("sign_in", "server_continue"),
        "onboarding_toast_shown:sign_in:invalid_server",
      ],
      [
        async (page) => {
          await button(page, "Back").click();
          await expect(heading(page, "Sign in to Thencee")).toBeVisible();
        },
        used("sign_in", "server_back"),
      ],
      [
        (page) => button(page, "Connect to your server").click(),
        used("sign_in", "connect_server"),
      ],
      [
        (page) => button(page, "Sign in to Thencee Cloud").click(),
        used("sign_in", "server_back"),
      ],
    ],
    signIn: finishSignIn,
  },
  {
    name: "Sign in · an unreachable server",
    options: {},
    ready: (page) => expect(button(page, "Continue with GitHub")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Connect to your server").click();
          await expect(heading(page, "Connect to your server")).toBeVisible();
          await setOnboarding(page, { reach: "unreachable" });
        },
        used("sign_in", "connect_server"),
      ],
      [
        async (page) => {
          await page
            .getByRole("textbox", { name: "Server address" })
            .fill("https://thencee.acme.test");
          await button(page, "Connect server").click();
          await expect(heading(page, "Can’t reach your server")).toBeVisible();
        },
        used("sign_in", "server_continue"),
      ],
      [
        async (page) => {
          await button(page, "Try again").click();
          await expect(heading(page, "Can’t reach your server")).toBeVisible();
          await expect(button(page, "Try again")).toBeEnabled();
        },
        used("sign_in", "try_again"),
      ],
      [
        async (page) => {
          await setOnboarding(page, { reach: "" });
          await button(page, "Edit server address").click();
          await expect(heading(page, "Connect to your server")).toBeVisible();
        },
        used("sign_in", "server_back"),
      ],
      [
        (page) => button(page, "Sign in to Thencee Cloud").click(),
        used("sign_in", "server_back"),
      ],
    ],
    signIn: finishSignIn,
  },
  {
    name: "Sign in · a server with no sign-in methods",
    options: { methods: { github: false, emailCode: false } },
    ready: (page) =>
      expect(heading(page, "No way to sign in yet")).toBeVisible(),
    steps: [
      [
        async (page) => {
          await button(page, "Change server").click();
          await expect(heading(page, "Connect to your server")).toBeVisible();
          await setOnboarding(page, { methods: undefined });
        },
        used("sign_in", "connect_server"),
      ],
      [
        (page) => button(page, "Sign in to Thencee Cloud").click(),
        used("sign_in", "server_back"),
      ],
    ],
    signIn: finishSignIn,
  },
  {
    name: "Sign in · Keychain Try again",
    options: { complete: "keychain_denied" },
    ready: (page) => expect(button(page, "Continue with GitHub")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await emailField(page).fill("maya@acme.dev");
          await button(page, "Continue with email").click();
          await expect(heading(page, "Check your inbox")).toBeVisible();
        },
        used("sign_in", "email_continue"),
      ],
      [
        async (page) => {
          await page.keyboard.type("123456");
          await expect(heading(page, "Can’t access Keychain")).toBeVisible();
        },
        used("sign_in", "code_entered"),
      ],
      [
        async (page) => {
          await button(page, "Try again").click();
          await expect(heading(page, "Can’t access Keychain")).toHaveCount(0);
        },
        used("sign_in", "keychain_retry"),
      ],
    ],
    signIn: async () => {},
  },
  {
    name: "Sign in · Keychain Back to sign-in",
    options: { begin: "keychain_denied" },
    ready: (page) => expect(button(page, "Continue with GitHub")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Continue with GitHub").click();
          await expect(heading(page, "Can’t access Keychain")).toBeVisible();
        },
        used("sign_in", "github"),
      ],
      [
        async (page) => {
          await setOnboarding(page, { begin: "" });
          await button(page, "Back to sign-in").click();
        },
        used("sign_in", "back"),
      ],
    ],
    signIn: finishSignIn,
  },
  {
    name: "Sign in · an invite on another server",
    options: { inviteLink: elsewhere, configure: "other" },
    ready: (page) =>
      expect(heading(page, "You’re invited to a project")).toBeVisible(),
    steps: [
      [
        async (page) => {
          await button(page, "Sign in to private.example.test").click();
          await expect(page.locator(".ob-toast")).toBeVisible();
        },
        used("sign_in", "use_invite_service"),
        "onboarding_toast_shown:sign_in:save_connection",
      ],
    ],
    signIn: async (page) => {
      await setOnboarding(page, { configure: "" });
      await button(page, "Dismiss invite").click();
      await finishSignIn(page);
    },
  },
  {
    name: "Location · Check again",
    options: { location: true },
    ready: (page) => expect(button(page, "Check again")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Check again").click();
          await expect(page.locator(".ob-toast")).toBeVisible();
        },
        used("location", "check_again"),
        "onboarding_toast_shown:location:still_not_found",
      ],
      [
        async (page) => {
          await setOnboarding(page, { location: false });
          await button(page, "Check again").click();
        },
        used("location", "check_again"),
      ],
    ],
  },
];

const back = (
  name: string,
  options: SignedOutOptions,
  step: string,
  title: string,
): Walk => ({
  name: `${name} · Back`,
  options,
  ready: (page) => expect(heading(page, title)).toBeVisible(),
  steps: [
    [
      (page) =>
        page.locator(".ob-shell__footer .ob-back, .ob-welcome__back").click(),
      used(step, "back"),
    ],
  ],
});

const stepWalks: Walk[] = [
  {
    name: "Profile",
    options: { step: "profile" },
    ready: (page) => expect(button(page, "Add photo")).toBeEnabled(),
    steps: [
      [(page) => button(page, "Add photo").click(), used("profile", "photo")],
      ...(
        [
          ["Developer", "developer"],
          ["Designer", "designer"],
          ["Product", "product"],
          ["Founder", "founder"],
          ["Other", "other"],
        ] as const
      ).map(([name, detail]): [Act, string] => [
        (page) => chip(page, "Role", name).click(),
        used("profile", "role", detail),
      ]),
      ...(
        [
          ["Claude Code", "claude_local"],
          ["Codex", "codex_local"],
          ["Cursor", "cursor"],
          ["GitHub Copilot", "copilot"],
          ["Gemini CLI", "gemini"],
          ["Windsurf", "windsurf"],
          ["Cline", "cline"],
          ["OpenCode", "opencode"],
          ["Zed", "zed"],
          ["Other", "other"],
        ] as const
      ).map(([name, detail]): [Act, string] => [
        (page) => chip(page, "Agents you use", name).click(),
        used("profile", "agent_chip", detail),
      ]),
      [
        async (page) => {
          await page.getByRole("textbox", { name: "Name" }).fill("Alex");
          await button(page, "Choose setup").click();
          await expect(heading(page, "Who are you?")).toHaveCount(0);
        },
        used("profile", "continue"),
      ],
    ],
  },
  {
    name: "Setup choice · three invites",
    options: { step: "setup", invites },
    ready: (page) =>
      expect(heading(page, "Where do you want to start?")).toBeVisible(),
    steps: [
      [
        (page) => page.getByRole("radio", { name: /^design-system/ }).click(),
        used("setup", "invite_option", "second"),
      ],
      [
        (page) => page.getByRole("radio", { name: /^mobile-app/ }).click(),
        used("setup", "invite_option", "third"),
      ],
      [
        (page) => page.getByRole("radio", { name: /^acme-web/ }).click(),
        used("setup", "invite_option", "first"),
      ],
      [
        (page) => page.getByRole("radio", { name: /^Just for me/ }).click(),
        used("setup", "setup_solo"),
      ],
    ],
  },
  {
    name: "Setup choice",
    options: { step: "setup" },
    ready: (page) =>
      expect(heading(page, "How will you use Thencee?")).toBeVisible(),
    steps: [
      [
        (page) => page.getByRole("radio", { name: /^With my team/ }).click(),
        used("setup", "setup_team"),
      ],
      [
        async (page) => {
          await button(page, "Choose projects").click();
          await expect(
            heading(page, "Which projects do you want to add?"),
          ).toBeVisible();
        },
        used("setup", "continue"),
      ],
    ],
  },
  back("Setup choice", { step: "setup" }, "setup", "How will you use Thencee?"),
  {
    name: "Pick a project · find and pick",
    options: { step: "discover", discover: history },
    ready: (page) => expect(button(page, "Find projects")).toBeEnabled(),
    steps: [
      [
        (page) =>
          page
            .locator(".ob-projects__header")
            .getByRole("button", { name: "Add a folder" })
            .click(),
        used("projects", "add_folder"),
      ],
      [
        async (page) => {
          await button(page, "Find projects").click();
          await expect(
            page.getByRole("checkbox", { name: /design-system/ }),
          ).toBeVisible();
        },
        used("projects", "find_projects"),
      ],
      [
        (page) => page.getByRole("checkbox", { name: /design-system/ }).check(),
        used("projects", "project_toggle"),
      ],
      [
        async (page) => {
          await button(page, "Choose what to share").click();
          await expect(
            heading(page, "What should your team see?"),
          ).toBeVisible();
        },
        used("projects", "continue"),
      ],
    ],
  },
  {
    name: "Pick a project · create a project",
    options: { step: "empty" },
    ready: (page) => expect(button(page, "Create a project")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Create a project").click();
          await expect(dialog(page)).toBeVisible();
        },
        used("projects", "create_project"),
      ],
      [
        (page) =>
          dialog(page)
            .getByRole("button", { name: /^Where/ })
            .click(),
        used("projects", "create_location"),
      ],
      [
        async (page) => {
          await dialog(page).getByRole("button", { name: "Cancel" }).click();
          await expect(dialog(page)).toHaveCount(0);
        },
        used("projects", "create_cancel"),
      ],
      [
        (page) => button(page, "Create a project").click(),
        used("projects", "create_project"),
      ],
      [
        async (page) => {
          await page.getByRole("textbox", { name: "Name" }).fill("billing");
          await button(page, "Create").click();
          await expect(
            page.getByRole("checkbox", { name: /billing/ }),
          ).toBeChecked();
        },
        used("projects", "create_confirm"),
      ],
    ],
  },
  {
    name: "Pick a project · history that can’t be read",
    options: { step: "discover", discover: null },
    ready: (page) => expect(button(page, "Find projects")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Find projects").click();
          await expect(
            page.getByRole("heading", {
              name: "Can’t read your coding history",
            }),
          ).toBeVisible();
        },
        used("projects", "find_projects"),
      ],
      [
        (page) => button(page, "Open System Settings").click(),
        used("projects", "open_system_settings"),
      ],
    ],
  },
  {
    name: "Pick a project · a folder that needs access",
    options: {
      step: "empty",
      pick: [notes.path],
      folders: { [notes.path]: null },
    },
    ready: (page) =>
      expect(
        page.locator(".ob-projects__state").getByRole("button", {
          name: "Add a folder",
        }),
      ).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await page
            .locator(".ob-projects__state")
            .getByRole("button", { name: "Add a folder" })
            .click();
          await expect(
            page.getByRole("heading", { name: "This folder needs access" }),
          ).toBeVisible();
        },
        used("projects", "add_folder"),
      ],
      [
        async (page) => {
          await setOnboarding(page, { folders: { [notes.path]: [notes] } });
          await button(page, "Try again").click();
          await expect(page.getByText("1 of 1 selected")).toBeVisible();
        },
        used("projects", "try_again"),
      ],
    ],
  },
  {
    name: "Pick a project · Give access",
    options: {
      step: "partial-access",
      draft: { reviewed: true, projects: blocked, selected: [] },
      pick: history[2].path,
    },
    ready: (page) =>
      expect(button(page, "Give access to acme-api")).toBeEnabled(),
    steps: [
      [
        (page) => button(page, "Give access to acme-api").click(),
        used("projects", "give_access"),
      ],
    ],
  },
  back(
    "Pick a project",
    {
      step: "select",
      draft: { reviewed: true, projects: history, selected: [web.path] },
    },
    "projects",
    "Which projects do you want to add?",
  ),
  {
    name: "Select what to share",
    options: sharing,
    ready: (page) =>
      expect(
        page.getByRole("switch", { name: "Share sessions" }),
      ).toBeEnabled(),
    steps: [
      [
        (page) =>
          page
            .getByRole("radiogroup", { name: "Where skills go" })
            .getByRole("radio", { name: "Private cloud" })
            .click(),
        used("sharing", "destination", "private"),
      ],
      [
        (page) =>
          page
            .getByRole("radiogroup", { name: "Where sessions go" })
            .getByRole("radio", { name: "Team shared" })
            .click(),
        used("sharing", "destination", "team_shared"),
      ],
      ...(["sessions", "skills", "memories"] as const).map(
        (kind): [Act, string] => [
          (page) => page.getByRole("switch", { name: `Share ${kind}` }).click(),
          used("sharing", "type_toggle", kind),
        ],
      ),
      [
        async (page) => {
          await button(page, "acme-web goes to acme-web").click();
          await page
            .getByRole("menuitemradio", { name: "Create a separate project" })
            .click();
        },
        used("sharing", "project_destination"),
      ],
      [
        (page) => button(page, "Set per project").click(),
        used("sharing", "per_project", "on"),
      ],
      [
        (page) => button(page, "Same for all projects").click(),
        used("sharing", "per_project", "off"),
      ],
      [
        async (page) => {
          await button(page, "Connect agents").click();
          await expect(heading(page, "What should your team see?")).toHaveCount(
            0,
          );
        },
        used("sharing", "continue"),
      ],
    ],
  },
  back(
    "Select what to share",
    sharing,
    "sharing",
    "What should your team see?",
  ),
  {
    name: "Connect agents",
    options: synced("agents"),
    ready: (page) =>
      expect(
        heading(page, "Which agents should use your library?"),
      ).toBeVisible(),
    steps: [
      ...(
        [
          ["Claude Code (local)", "claude_local"],
          ["Codex (hosted)", "codex_hosted"],
          ["Claude Code (hosted)", "claude_hosted"],
        ] as const
      ).map(([name, detail]): [Act, string] => [
        (page) => button(page, `Connect ${name}`).click(),
        used("agents", "agent_connect", detail),
      ]),
      ...(
        [
          ["Cursor", "cursor"],
          ["GitHub Copilot", "copilot"],
          ["Gemini CLI", "gemini"],
          ["Windsurf", "windsurf"],
          ["Cline", "cline"],
          ["OpenCode", "opencode"],
          ["Zed", "zed"],
        ] as const
      ).map(([name, detail]): [Act, string] => [
        (page) => button(page, `Set up ${name}`).click(),
        used("agents", "agent_setup", detail),
      ]),
      [
        async (page) => {
          await button(page, "Try a prompt").click();
          await expect(heading(page, "Want to see it work?")).toBeVisible();
        },
        used("agents", "continue"),
      ],
    ],
  },
  {
    name: "Connect agents · Retry and Skip",
    options: synced("agents", { install: { codex: "problem" } }),
    ready: (page) =>
      expect(button(page, "Connect Codex (local)")).toBeEnabled(),
    steps: [
      [
        (page) => button(page, "Connect Codex (local)").click(),
        used("agents", "agent_connect", "codex_local"),
        "onboarding_toast_shown:agents:agent_connect",
      ],
      [
        (page) => button(page, "Retry Codex (local)").click(),
        used("agents", "agent_retry", "codex_local"),
      ],
      [
        async (page) => {
          await button(page, "Skip").click();
          await expect(
            heading(page, "Which agents should use your library?"),
          ).toHaveCount(0);
        },
        used("agents", "skip"),
      ],
    ],
  },
  back(
    "Connect agents",
    synced("agents"),
    "agents",
    "Which agents should use your library?",
  ),
  {
    name: "Try a prompt",
    options: synced("prompt"),
    clock: true,
    ready: (page) =>
      expect(heading(page, "Want to see it work?")).toBeVisible(),
    steps: [
      ...(["first", "second", "third"] as const).map(
        (detail, index): [Act, string] => [
          (page) => button(page, `Copy prompt ${index + 1}`).click(),
          used("prompt", "prompt_copy", detail),
        ],
      ),
      [
        async (page) => {
          await page.clock.fastForward(65_000);
          await button(page, "Do this later").click();
          await expect(heading(page, "Want to see it work?")).toHaveCount(0);
        },
        used("prompt", "later"),
      ],
    ],
  },
  {
    name: "Try a prompt · Invite team",
    options: synced("prompt"),
    ready: (page) => expect(button(page, "Invite team")).toBeEnabled(),
    steps: [
      [
        async (page) => {
          await button(page, "Invite team").click();
          await expect(heading(page, "Who’s on your team?")).toBeVisible();
        },
        used("prompt", "continue"),
      ],
    ],
  },
  back("Try a prompt", synced("prompt"), "prompt", "Want to see it work?"),
  {
    name: "Invite team",
    options: synced("invite"),
    ready: (page) => expect(heading(page, "Who’s on your team?")).toBeVisible(),
    steps: [
      [
        async (page) => {
          await page
            .getByRole("textbox", { name: "Emails" })
            .fill("maya@acme.com, sam@acme.com,");
          await button(page, "Remove sam@acme.com").click();
        },
        used("invite", "email_remove"),
      ],
      [
        async (page) => {
          await button(page, "Invite to all projects").click();
          await page.getByRole("menuitemradio", { name: "acme-web" }).click();
        },
        used("invite", "invite_project", "one"),
      ],
      [
        async (page) => {
          await button(page, "Invite to acme-web").click();
          await page
            .getByRole("menuitemradio", { name: "All projects" })
            .click();
        },
        used("invite", "invite_project", "all"),
      ],
      [
        (page) => button(page, "Copy link").click(),
        used("invite", "invite_copy_link"),
      ],
      [
        async (page) => {
          await button(page, "Send invite").click();
          await expect(page.locator(".ob-invited")).toContainText(
            "maya@acme.com",
          );
        },
        used("invite", "invite_send"),
      ],
      [
        async (page) => {
          await button(page, "Finish setup").click();
          await expect(heading(page, "Who’s on your team?")).toHaveCount(0);
        },
        used("invite", "continue"),
      ],
    ],
  },
  back("Invite team", synced("invite"), "invite", "Who’s on your team?"),
  {
    name: "Welcome",
    options: synced("welcome"),
    ready: (page) => expect(button(page, "Open Thencee")).toBeEnabled(),
    steps: [
      [
        (page) => button(page, "Open Thencee").click(),
        used("welcome", "open_home"),
      ],
    ],
  },
  {
    name: "Welcome · Back",
    options: synced("welcome"),
    ready: (page) => expect(button(page, "Open Thencee")).toBeEnabled(),
    steps: [[(page) => button(page, "Back").click(), used("welcome", "back")]],
  },
  {
    name: "Join dialog",
    options: {
      step: "select",
      draft: { reviewed: true, projects: history, selected: [web.path] },
      preview,
      join: "fail",
    },
    ready: (page) => expect(page.getByText("1 of 7 selected")).toBeVisible(),
    steps: [
      [
        async (page) => {
          await openLink(page, joinLink);
          await dialog(page).getByRole("button", { name: "Cancel" }).click();
          await expect(dialog(page)).toHaveCount(0);
        },
        used("join", "join_cancel"),
      ],
      [
        async (page) => {
          await openLink(page, joinLink);
          await button(page, "Join acme-web").click();
          await expect(toastAction(page)).toBeVisible();
        },
        used("join", "join"),
        "onboarding_toast_shown:join:join",
      ],
      [(page) => toastAction(page).click(), used("join", "toast_action")],
    ],
  },
  {
    name: "Join dialog · an expired invite",
    options: {
      step: "select",
      draft: { reviewed: true, projects: history, selected: [web.path] },
      preview: { status: "unavailable", invitedBy: "Maya" },
    },
    ready: (page) => expect(page.getByText("1 of 7 selected")).toBeVisible(),
    steps: [
      [
        async (page) => {
          await openLink(page, joinLink);
          await button(page, "Back to setup").click();
        },
        used("join", "expired_back"),
      ],
    ],
  },
  {
    name: "Background sync modal",
    options: {
      plugins: { claude: "installed", codex: "installed" },
      background: "fail",
      home: { draft: {} },
    },
    ready: (page) =>
      expect(page.getByRole("dialog", { name: team })).toBeVisible(),
    steps: [
      [
        async (page) => {
          await dialog(page).getByRole("button", { name: "Turn on" }).click();
          await expect(toastAction(page)).toBeVisible();
        },
        used("background_sync", "background_on"),
        "onboarding_toast_shown:background_sync:background_on",
      ],
      [
        (page) => toastAction(page).click(),
        used("background_sync", "toast_action"),
      ],
      [
        async (page) => {
          await dialog(page).getByRole("button", { name: "Not now" }).click();
          await expect(dialog(page)).toHaveCount(0);
        },
        used("background_sync", "background_not_now"),
      ],
    ],
  },
  {
    name: "Background sync modal · login item off",
    options: {
      plugins: { claude: "installed", codex: "installed" },
      background: "login-item",
      home: { draft: {} },
    },
    ready: (page) =>
      expect(page.getByRole("dialog", { name: team })).toBeVisible(),
    steps: [
      [
        (page) => dialog(page).getByRole("button", { name: "Turn on" }).click(),
        used("background_sync", "background_on"),
      ],
      [
        (page) =>
          dialog(page)
            .getByRole("button", { name: "Open System Settings" })
            .click(),
        used("background_sync", "open_system_settings"),
      ],
    ],
  },
  {
    name: "Home checklist · copy steps and background sync",
    options: home(),
    ready: (page) =>
      expect(
        page.getByRole("region", { name: "Finish setting up Thencee" }),
      ).toBeVisible(),
    steps: [
      [
        (page) =>
          homeStep(page, "Run your first prompt")
            .getByRole("button", { name: "Copy" })
            .click(),
        used("home", "prompt_copy", "first"),
      ],
      [
        (page) =>
          homeStep(page, "Invite a teammate")
            .getByRole("button", { name: "Copy link" })
            .click(),
        used("home", "invite_copy_link"),
      ],
      [
        async (page) => {
          await homeStep(page, "Turn on background sync")
            .getByRole("button", { name: "Turn on" })
            .click();
          await expect(page.getByRole("dialog", { name: team })).toBeVisible();
        },
        used("home", "background_on"),
      ],
    ],
  },
  {
    name: "Home checklist · Turn on sharing",
    options: home(
      {
        home: {
          sharing: { session: false, skill: false, memory: false, plan: false },
        },
      },
      {
        share: {
          session: { on: false, to: "private" },
          skill: { on: false, to: "team" },
          memory: { on: false, to: "team" },
        },
      },
    ),
    ready: (page) => expect(homeStep(page, "Turn on sharing")).toBeVisible(),
    steps: [
      [
        (page) =>
          homeStep(page, "Turn on sharing")
            .getByRole("button", { name: "Turn on" })
            .click(),
        used("home", "type_toggle", "on"),
      ],
    ],
  },
  {
    name: "Home checklist · Connect a GitHub repo",
    options: home(),
    ready: (page) =>
      expect(homeStep(page, "Connect a GitHub repo")).toBeVisible(),
    steps: [
      [
        (page) =>
          homeStep(page, "Connect a GitHub repo")
            .getByRole("button", { name: "Connect" })
            .click(),
        used("home", "github"),
      ],
    ],
  },
  {
    name: "Home checklist · Connect a second agent",
    options: home({ plugins: { claude: "installed" } }),
    ready: (page) =>
      expect(homeStep(page, "Connect a second agent")).toBeVisible(),
    steps: [
      [
        (page) =>
          homeStep(page, "Connect a second agent")
            .getByRole("button", { name: "Connect" })
            .click(),
        used("home", "agent_connect"),
      ],
    ],
  },
  {
    name: "Home checklist · View a finished step",
    options: home(),
    ready: (page) =>
      expect(homeStep(page, "Connect a second agent")).toBeVisible(),
    steps: [
      [
        (page) =>
          homeStep(page, "Connect a second agent")
            .getByRole("button", { name: "View" })
            .click(),
        used("home", "view"),
      ],
    ],
  },
];

const walks = [...signInWalks, ...stepWalks];

for (const walk of walks)
  test(`${walk.name}: each control sends onboarding_control_used, with listed values`, async ({
    page,
  }) => {
    test.setTimeout(120_000);
    if (walk.clock) await page.clock.install();
    else await page.clock.setFixedTime(drawnAt);
    await signedOut(page, walk.options);
    await walk.ready(page);
    const expected: string[] = [];
    for (const [act, ...events] of walk.steps) {
      await act(page);
      expected.push(...events);
      if (!walk.signIn) await arrives(page, expected);
    }
    await walk.signIn?.(page);
    await arrives(page, expected);
    const sent = (await usage(page)).filter((event) =>
      /^onboarding_(control_used|toast_shown):/.test(event),
    );
    expect(sent.filter((event) => !listed(event))).toEqual([]);
  });

interface Unsent {
  name: string;
  step: string;
  pressed: string[];
  run: (page: Page) => Promise<unknown>;
  signIn?: Act;
}
const unsent: Unsent[] = [
  {
    name: "Try again on “Thencee couldn’t start”",
    step: "startup",
    pressed: [],
    run: async (page) => {
      await signedOut(page, { startup: "failed" });
      await expect(heading(page, "Thencee couldn’t start")).toBeVisible();
      await setOnboarding(page, { startup: undefined });
      await button(page, "Try again").click();
    },
    signIn: finishSignIn,
  },
  {
    name: "Dismiss invite on “You’re invited to a project”",
    step: "sign_in",
    pressed: [
      used("sign_in", "email_continue"),
      used("sign_in", "code_entered"),
    ],
    run: async (page) => {
      await signedOut(page, { inviteLink: elsewhere });
      await button(page, "Dismiss invite").click();
    },
    signIn: finishSignIn,
  },
  {
    name: "Try again in the “Couldn’t save your connection.” toast",
    step: "sign_in",
    pressed: [
      used("sign_in", "email_continue"),
      used("sign_in", "code_entered"),
    ],
    run: async (page) => {
      await signedOut(page, { configure: "other" });
      await emailField(page).fill("maya@acme.dev");
      await button(page, "Continue with email").click();
      await setOnboarding(page, { configure: "" });
      await toastAction(page).click();
    },
    signIn: async (page) => {
      await expect(heading(page, "Check your inbox")).toBeVisible();
      await page.keyboard.type("123456");
      await expect(heading(page, "Check your inbox")).toHaveCount(0);
    },
  },
  {
    name: "Try again in the toast for a project that couldn’t be created",
    step: "projects",
    pressed: [
      used("projects", "create_project"),
      used("projects", "create_confirm"),
    ],
    run: async (page) => {
      await signedOut(page, { step: "empty", create: "exists" });
      await button(page, "Create a project").click();
      await page.getByRole("textbox", { name: "Name" }).fill("billing");
      await button(page, "Create").click();
      await expect(toastAction(page)).toBeVisible();
      await toastAction(page).click();
      await expect(dialog(page)).toBeVisible();
    },
  },
];

for (const control of unsent)
  test(`${control.name} sends onboarding_control_used`, async ({ page }) => {
    await page.clock.setFixedTime(drawnAt);
    await control.run(page);
    await control.signIn?.(page);
    await arrives(page, control.pressed);
    const sent = async () =>
      (await usage(page)).filter((event) =>
        event.startsWith(`onboarding_control_used:${control.step}:`),
      ).length;
    await expect
      .poll(sent, { timeout: 5_000 })
      .toBe(control.pressed.length + 1);
  });

test("the walks press every control the catalogue lists, with every detail, on every step that has controls", () => {
  const expected = [
    ...walks.flatMap(({ steps }) => steps.flatMap(([, ...events]) => events)),
    used("startup", "try_again"),
  ]
    .filter((event) => event.startsWith("onboarding_control_used:"))
    .map((event) => event.split(":").slice(1));
  expect(
    expected.filter(
      (parts) => !listed(["onboarding_control_used", ...parts].join(":")),
    ),
  ).toEqual([]);
  const { step, control, detail } = catalogue.onboarding_control_used;
  expect(new Set(expected.map((parts) => parts[0]))).toEqual(new Set(step));
  expect(new Set(expected.map((parts) => parts[1]))).toEqual(new Set(control));
  expect(new Set(expected.map((parts) => parts[2]))).toEqual(new Set(detail));
});

const toastsOutsideFailures: {
  name: string;
  event: string;
  run: (page: Page) => Promise<unknown>;
  signIn?: Act;
}[] = [
  {
    name: "Sign in · a Terms link the browser won’t open",
    event: "sign_in:link_open",
    run: async (page) => {
      await signedOut(page, { legal: "fail" });
      await page.getByRole("link", { name: "Terms" }).click();
      await expect(
        page.getByText("Couldn’t open the link in your browser."),
      ).toBeVisible();
    },
    signIn: finishSignIn,
  },
  {
    name: "Profile · a photo that can’t be read",
    event: "profile:other",
    run: async (page) => {
      await signedOut(page, { step: "profile" });
      await expect(button(page, "Add photo")).toBeEnabled();
      await page.getByLabel("Upload profile photo").setInputFiles({
        name: "photo.gif",
        mimeType: "image/gif",
        buffer: Buffer.from("GIF89a"),
      });
      await expect(page.locator(".ob-toast")).toBeVisible();
    },
  },
  {
    name: "Home · a prompt that can’t be copied",
    event: "home:other",
    run: async (page) => {
      await signedOut(page, home({ clipboard: false }));
      await homeStep(page, "Run your first prompt")
        .getByRole("button", { name: "Copy" })
        .click();
      await expect(page.getByText("Couldn’t copy the prompt.")).toBeVisible();
    },
  },
  {
    name: "Home · an invite link that can’t be copied",
    event: "home:invite_copy",
    run: async (page) => {
      await signedOut(page, home({ clipboard: false }));
      await homeStep(page, "Invite a teammate")
        .getByRole("button", { name: "Copy link" })
        .click();
      await expect(
        page.getByText(/Couldn’t copy\. Select the link/),
      ).toBeVisible();
    },
  },
  {
    name: "Background sync modal · turned on",
    event: "background_sync:background_enabled",
    run: async (page) => {
      await signedOut(page, {
        plugins: { claude: "installed", codex: "installed" },
        home: { draft: {} },
      });
      await page
        .getByRole("dialog", { name: team })
        .getByRole("button", { name: "Turn on" })
        .click();
      await expect(page.getByText("Background sync is on.")).toBeVisible();
    },
  },
];

for (const failure of failures)
  test(`${failure.name}: the toast sends onboarding_toast_shown with its kind`, async ({
    page,
  }) => {
    await page.clock.setFixedTime(drawnAt);
    await failure.open(page);
    await failure.trigger(page);
    await expect(page.locator(".ob-toast__message")).toHaveText(
      failure.message,
    );
    await failure.signIn?.(page);
    await arrives(page, [`onboarding_toast_shown:${failure.event}`]);
  });

for (const toast of toastsOutsideFailures)
  test(`${toast.name}: the toast sends onboarding_toast_shown with its kind`, async ({
    page,
  }) => {
    await page.clock.setFixedTime(drawnAt);
    await toast.run(page);
    await toast.signIn?.(page);
    await arrives(page, [`onboarding_toast_shown:${toast.event}`]);
  });

test("the toast tests cover every kind the catalogue lists", () => {
  const kinds = new Set(
    [...failures, ...toastsOutsideFailures].map(
      ({ event }) => event.split(":")[1],
    ),
  );
  expect(
    catalogue.onboarding_toast_shown.kind.filter((kind) => !kinds.has(kind)),
  ).toEqual([]);
  expect(
    [...failures, ...toastsOutsideFailures]
      .map(({ event }) => `onboarding_toast_shown:${event}`)
      .filter((event) => !listed(event)),
  ).toEqual([]);
});
