import type { Page } from "@playwright/test";

export interface SignedOutOptions {
  startup?: "pending" | "failed";
  /** The browser refuses to open the Terms and Privacy Policy links. */
  legal?: "fail";
  /** null keeps sign-in options loading. */
  methods?: {
    github?: boolean;
    emailCode?: boolean;
    password?: boolean;
  } | null;
  selfHosted?: boolean;
  /** Each lists the problem the next call fails with; "" succeeds. */
  begin?: string;
  complete?: string;
  configure?: string;
  reach?: string;
  retry?: string;
  /** The only code that signs in; any code does when unset. */
  code?: string;
  pendingEmail?: string;
  inviteLink?: string;
  location?: boolean;
  /** Signed in and inside onboarding, on this step. */
  step?:
    | "profile"
    | "setup"
    | "discover"
    | "empty"
    | "access-error"
    | "select"
    | "partial-access"
    | "sharing"
    | "syncing"
    | "ready"
    | "offline"
    | "sync-error"
    /** Saved by older builds, which the app maps to the new steps. */
    | "scanning"
    | "folder"
    | "projects"
    | "review"
    | "retrying"
    | "background"
    | "background-off"
    | "claude"
    | "codex"
    | "finish-setup"
    | "invite";
  /** Merged over the saved onboarding draft. */
  draft?: Record<string, unknown>;
  /** The saved draft outlives a reload, as the native one does. */
  keep?: boolean;
  /** Calls that wait for release(page), one entry per call: an action, or "discover-folder" for reading a chosen folder. */
  hold?: string[];
  /** The history scan stopped early. */
  partial?: "truncated" | "incomplete";
  /** What checking saved folders finds, by path: false needs access, null is gone, "history" is gone unless it was picked. Others are readable. */
  checks?: Record<string, boolean | null | "history">;
  /** Projects the account can already see. */
  catalog?: Record<string, unknown>[];
  /** History the scan finds; null fails it, "pending" never answers. */
  discover?: ProjectRow[] | null | "pending";
  /** What a chosen folder holds, by path; null fails the read. */
  folders?: Record<string, ProjectRow[] | null>;
  /** What the folder picker answers with. */
  pick?: string | string[] | null;
  create?: string;
  access?: string;
  review?: string;
  /** What the server knows about the chosen folders. */
  reviewed?: Record<string, unknown>;
  /** What the account profile loads as; null fails the load. */
  profile?: Record<string, unknown> | null;
  /** Invites waiting for the signed-in address. */
  invites?: {
    projectId: string;
    projectName: string;
    inviterName?: string;
    members?: number;
  }[];
  saveProfile?: string;
  accept?: string;
  checkpoint?: string;
  setup?: "team" | "solo";
  /** What the running sync reports next, merged over the saved draft. */
  job?: Record<string, unknown>;
  /** What starting or retrying sync answers; without it sync never answers. */
  sync?: Record<string, unknown>;
  /** The plugin status of each local agent, as the app's plugin check names it. */
  plugins?: Partial<Record<"claude" | "codex", string>>;
  /** The status an install ends with; "problem" fails the call. */
  install?: Partial<Record<"claude" | "codex", string>>;
  /** The assistants that choosing another server, or signing in as another account, leaves to the person to sign out. */
  signOutsLeft?: ("codex" | "claude" | "opencode" | "pi" | "antigravity")[];
  hosted?: {
    offered?: string[];
    address?: string | null;
    connected?: string[];
    expired?: string[];
  };
  activity?: { call?: boolean; read?: boolean; write?: boolean };
  /** The Invite step: who is invited, and what sending and linking answer. */
  team?: {
    email?: boolean;
    /** false is a server that takes one project and one email at a time. */
    batch?: boolean;
    invited?: (string | { email: string; projectIds: string[] })[];
    send?:
      | "fail"
      | "pending"
      | {
          sent?: string[];
          problems?: { email: string; reason: "invalid" | "invited" }[];
          failed?: string[];
        };
    link?: string | null;
  };
  /** Signed in with setup finished, on Home for acme-web. */
  home?: {
    /** Merged over the finished setup draft. */
    draft?: Record<string, unknown>;
    /** Whether background sync is on; null when never asked. */
    background?: boolean | null;
    /** acme-web's folder is linked to a GitHub repository. */
    repository?: boolean;
    /** What acme-web shares, by type. */
    sharing?: Record<string, boolean>;
    /** People in acme-web besides alex. */
    teammates?: string[];
    /** A shared skill from this teammate is in acme-web. */
    skillFrom?: string;
    /** Local changes in acme-web waiting for review, which Reviews lists. */
    drafts?: Record<string, unknown>[];
  };
  /** What turning on background sync answers; "pending" never answers. */
  background?: "on" | "login-item" | "fail" | "pending";
  /** What an invite link previews as; "pending" never answers. */
  preview?: Record<string, unknown> | "pending";
  /** What joining from a link answers; it succeeds when unset. */
  join?: "fail" | "pending";
  /** false refuses every copy. */
  clipboard?: false;
  /** Fails the next attempt to open a web page. */
  browser?: false;
}

export interface ProjectRow {
  path: string;
  displayPath: string;
  name: string;
  sources: ("claude" | "codex")[];
  readable?: boolean;
  sessions?: number;
  sessionsPartial?: boolean;
  lastActiveAt?: number;
  created?: boolean;
  folderPick?: boolean;
  relevance?: number;
  repository?: string;
  worktreePaths?: string[];
  linkedWorktreePaths?: string[];
  projectId?: string;
  status?: string;
}

/** The moment the Projects frames were drawn at, which their dates imply. */
export const drawnAt = new Date("2026-12-09T12:00:00");
const ago = (minutes: number) => drawnAt.getTime() - minutes * 60_000;
const row = (
  name: string,
  folder: string,
  sources: ProjectRow["sources"],
  sessions: number,
  minutes: number,
  label = name,
): ProjectRow => ({
  path: `/Users/alex/${folder}/${name}`,
  displayPath: `~/${folder}/${name}`,
  name: label,
  sources,
  sessions,
  sessionsPartial: false,
  lastActiveAt: ago(minutes),
});
export const history: ProjectRow[] = [
  row("orka-public", "Developer", ["claude", "codex"], 22, 120, "Orka Public"),
  row("acme-web", "Developer", ["claude", "codex"], 48, 20),
  row("acme-api", "Developer", ["claude"], 31, 26 * 60),
  row("design-system", "Developer", ["codex"], 9, 3 * 24 * 60),
  row("mobile-app", "Code", ["claude", "codex"], 14, 7 * 24 * 60),
  row("infra", "Code", ["codex"], 6, 11 * 24 * 60),
  row("docs-site", "Developer", ["claude"], 3, 18 * 24 * 60),
];

const homeAgo = (minutes: number) => new Date(ago(minutes)).toISOString();
/** acme-web's library as Home draws it: newest first, then older work. */
export const homeLibrary = (
  [
    ["passkey-sign-in", "session", "Add passkey sign-in", 12],
    [
      "checkout-retries",
      "memory",
      "Checkout retries reuse the idempotency key",
      40,
    ],
    ["retry-checkout", "session", "Retry checkout on timeout", 60],
    ["release-notes", "skill", "release-notes", 120],
    ["passkey-rollout", "plan", "Passkey rollout", 180],
    ["flaky-cart", "session", "Fix flaky cart test", 300],
    ["session-timeouts", "session", "Raise session timeouts", 20 * 60],
    [
      "payment-confirmation",
      "session",
      "Review payment confirmation flow",
      26 * 60,
    ],
    ["declined-cards", "session", "Add fallback for declined cards", 27 * 60],
    ["cart-totals", "session", "Cache cart totals", 2 * 24 * 60],
    ["search-ranking", "session", "Tune search ranking", 3 * 24 * 60],
    ["orders-export", "session", "Export orders as CSV", 4 * 24 * 60],
    ["api-errors", "memory", "API errors carry a stable code", 2 * 24 * 60],
    ["feature-flags", "memory", "Feature flags live in config", 3 * 24 * 60],
    ["test-data", "memory", "Tests build their own data", 4 * 24 * 60],
    ["release-train", "memory", "Releases go out on Tuesdays", 5 * 24 * 60],
    ["review", "skill", "review", 6 * 24 * 60],
  ] as const
).map(([id, kind, title, minutes]) => ({
  resourceId: id,
  projectId: "acme-web",
  sourceId: "desktop",
  source: "claude",
  kind,
  title,
  owner: "alex",
  updatedBy: "alex",
  updatedAt: homeAgo(minutes),
  deleted: false,
  revision: 1,
  logicalPath: `claude/${id}`,
  files: [
    {
      path:
        kind === "skill"
          ? "SKILL.md"
          : kind === "session"
            ? "session.jsonl"
            : "content.md",
      hash: `hash-${id}`,
      size: 10,
    },
  ],
}));

export type OnboardingWindow = Window & {
  onboarding2: {
    calls: [string, Record<string, unknown>][];
    options: SignedOutOptions;
    copied: string[];
    link: string | null;
    held: (() => void)[];
    connected: (() => void) | null;
  };
};

export const onboardingCalls = (page: Page, command: string) =>
  page.evaluate(
    (command) =>
      (window as unknown as OnboardingWindow).onboarding2.calls
        .filter(([name]) => name === command)
        .map(([, args]) => args),
    command,
  );

export const onboardingCopied = (page: Page) =>
  page.evaluate(
    () => (window as unknown as OnboardingWindow).onboarding2.copied,
  );

export const setOnboarding = (page: Page, options: SignedOutOptions) =>
  page.evaluate((options) => {
    Object.assign(
      (window as unknown as OnboardingWindow).onboarding2.options,
      options,
    );
  }, options);

/** Delivers a link the way macOS hands one to the running app. */
export const openLink = (page: Page, link: string) =>
  page.evaluate((link) => {
    (window as unknown as OnboardingWindow).onboarding2.link = link;
  }, link);

/** Answers every held call; later calls are not held. */
export const release = (page: Page) =>
  page.evaluate(() => {
    (window as unknown as OnboardingWindow).onboarding2.held
      .splice(0)
      .forEach((resume) => resume());
  });

export const heldCalls = (page: Page) =>
  page.evaluate(
    () => (window as unknown as OnboardingWindow).onboarding2.held.length,
  );

/** Native confirms that sync attached a project folder. */
export const confirmConnection = (page: Page) =>
  page.evaluate(() =>
    (window as unknown as OnboardingWindow).onboarding2.connected?.(),
  );

const keptDraft = "onboarding-2-draft";
/** The draft as last saved, when options.keep is set. */
export const savedDraft = (page: Page) =>
  page.evaluate(
    (key) =>
      JSON.parse(sessionStorage.getItem(key) ?? "null") as Record<
        string,
        unknown
      > | null,
    keptDraft,
  );

export const cloud = "https://api.tryorca.ai";

export async function signedOut(page: Page, options: SignedOutOptions = {}) {
  await page.addInitScript(
    ({ options, cloud, library, acmeWeb, kept }) => {
      const calls: [string, Record<string, unknown>][] = [];
      const copied: string[] = [];
      const control = {
        calls,
        options,
        copied,
        link: null as string | null,
        held: [] as (() => void)[],
        connected: null as (() => void) | null,
        signOuts: [] as string[],
        signOutNotice: "",
      };
      let signOutChanges = 0;
      // Records them and asks for one notice, as the native side does.
      const leaveSignOuts = () => {
        if (!options.signOutsLeft) return;
        control.signOuts = [...options.signOutsLeft];
        control.signOutNotice = `fixture-sign-outs-${++signOutChanges}`;
      };
      const restored = options.keep
        ? (JSON.parse(sessionStorage.getItem(kept) ?? "null") as Record<
            string,
            unknown
          > | null)
        : null;
      const keep = () => {
        if (options.keep && state.onboarding)
          sessionStorage.setItem(kept, JSON.stringify(state.onboarding.draft));
      };
      Object.defineProperty(navigator, "clipboard", {
        configurable: true,
        value: {
          writeText: async (text: string) => {
            if (options.clipboard === false) throw new Error("denied");
            copied.push(text);
          },
        },
      });
      const fail = (problem: string | undefined) => {
        if (problem) throw new Error(`problem:${problem}`);
      };
      const home = options.home;
      const finished = home
        ? {
            step: "ready",
            at: "welcome",
            setup: "team",
            reviewed: true,
            folder: "",
            projects: [{ ...acmeWeb, projectId: "acme-web" }],
            selected: [acmeWeb.path],
            share: {
              session: { on: true, to: "private" },
              skill: { on: true, to: "team" },
              memory: { on: true, to: "team" },
            },
            ...home.draft,
          }
        : null;
      const state = {
        user:
          options.location === undefined && !options.step && !home
            ? null
            : "alex",
        profile: "default",
        config: options.selfHosted
          ? null
          : { apiUrl: cloud, syncMinutes: 15, mode: "cloud" },
        projects: home
          ? [
              {
                id: "acme-web",
                name: "acme-web",
                path: acmeWeb.path,
                role: "owner",
                sources: [
                  {
                    id: "desktop",
                    name: "acme-web",
                    path: acmeWeb.path,
                    folderState: "connected",
                    gitRepository: true,
                    repository: home.repository
                      ? {
                          id: "1",
                          fullName: "acme/acme-web",
                          cloneUrl: "https://github.com/acme/acme-web",
                          defaultBranch: "main",
                          private: true,
                          revision: 1,
                        }
                      : null,
                  },
                ],
                sharing: {
                  session: true,
                  skill: true,
                  memory: true,
                  plan: true,
                  env: false,
                  ...home.sharing,
                },
              },
            ]
          : (options.catalog ?? []),
        ...(home?.drafts && { drafts: home.drafts }),
        resources: home
          ? [
              ...library,
              ...(home.skillFrom
                ? [
                    {
                      ...library[3],
                      resourceId: "teammate-skill",
                      title: "deploy-checklist",
                      owner: home.skillFrom,
                      updatedBy: home.skillFrom,
                      updatedAt: library[15].updatedAt,
                      logicalPath: "claude/teammate-skill",
                    },
                  ]
                : []),
            ]
          : [],
        governance: home
          ? [
              {
                projectId: "acme-web",
                catalog: {
                  access: {},
                  members: [
                    { id: "alex", role: "owner" },
                    ...(home.teammates ?? []).map((name) => ({
                      id: name,
                      role: "member",
                      name,
                    })),
                  ],
                },
              },
            ]
          : [],
        bindings: [],
        conflicts: [],
        activity: [],
        outbox: [],
        errors: [],
        sync: home ? { online: true } : null,
        daemon: home ? { running: true } : null,
        devices: [],
        deviceId: "onboarding-2",
        background: home ? (home.background ?? null) : null,
        accountProfile: null as Record<string, unknown> | null,
        onboarding: home
          ? {
              active: false,
              completed: true,
              draft: finished as Record<string, unknown>,
              setup: null,
              home: finished as Record<string, unknown> | null,
              location: { ok: true, path: "/Applications/Thencee.app" },
            }
          : options.location !== undefined || options.step
            ? {
                active: true,
                completed: false,
                draft: options.step
                  ? (restored ?? {
                      step: options.step,
                      projects: [],
                      selected: [],
                      folder: "",
                      setup: options.setup,
                      ...options.draft,
                    })
                  : null,
                setup: null,
                home: null as Record<string, unknown> | null,
                location: options.step
                  ? { ok: true, path: "/Applications/Thencee.app" }
                  : { ok: false, reason: "dmg" },
              }
            : null,
      };
      const never = () => new Promise<never>(() => {});
      Object.assign(window, {
        onboarding2: control,
        isTauri: true,
        __TAURI_INTERNALS__: {
          transformCallback: () => 1,
          unregisterCallback: () => {},
          invoke: async (command: string, args: Record<string, unknown>) => {
            calls.push([command, args]);
            if (command === "snapshot") {
              if (options.startup === "pending") await new Promise(() => {});
              if (options.startup === "failed")
                throw new Error("Its local data wouldn’t open.");
              return { ...state };
            }
            if (command === "open_legal_link" && options.legal === "fail")
              throw new Error("problem:other");
            if (command === "invite_preview") {
              if (options.preview === "pending") await never();
              return options.preview ?? { status: "unsupported" };
            }
            if (command === "cloud_action" && args.action === "join") {
              if (options.join === "pending") await never();
              if (options.join === "fail") throw new Error("problem:other");
              return { id: "acme-web" };
            }
            if (command === "cloud_action" && args.action === "invite")
              return {
                token: "8fK2mQ4v9",
                url: "https://thencee.com/j/8fK2mQ4v9",
              };
            if (command === "cancel_project_setup") return null;
            if (
              command === "governance_command" &&
              args.action === "catalog" &&
              home?.drafts
            )
              return {
                governed: true,
                owner: true,
                policyRevision: 1,
                policy: {},
                access: {},
                members: [],
                memberRules: [],
                resourceCount: 0,
                requests: [],
              };
            if (
              command === "repository_command" &&
              args.action === "capabilities"
            )
              return { enabled: Boolean(home) };
            if (command === "plugin:deep-link|get_current")
              return options.inviteLink ? [options.inviteLink] : [];
            if (command === "sign_in_problem")
              return String(args.error).startsWith("problem:")
                ? String(args.error).slice(8)
                : "other";
            if (command === "auth_capabilities") {
              fail(options.reach);
              if (options.methods === null) await new Promise(() => {});
              return {
                version: 1,
                auth: {
                  password: options.methods?.password ?? false,
                  github: options.methods?.github ?? true,
                  magicLink: options.methods?.emailCode ?? true,
                  emailCode: options.methods?.emailCode ?? true,
                },
              };
            }
            if (command === "configure" || command === "switch_service") {
              fail(options.configure);
              const config = args.config as typeof state.config;
              if (config?.apiUrl !== state.config?.apiUrl) leaveSignOuts();
              state.config = config;
              return null;
            }
            if (command === "begin_sign_in") {
              fail(options.begin);
              return { pending: true };
            }
            if (command === "sign_in") {
              fail(options.complete);
              state.user = "alex";
              leaveSignOuts();
              return { signedIn: true };
            }
            if (command === "complete_sign_in") {
              fail(options.complete);
              if (options.code && args.code && args.code !== options.code)
                throw new Error("problem:other");
              state.user = "alex";
              leaveSignOuts();
              state.onboarding ??= {
                active: true,
                completed: false,
                draft: null,
                setup: null,
                home: null,
                location: { ok: true, path: "/Applications/Thencee.app" },
              };
              return { signedIn: true };
            }
            if (command === "retry_sign_in_storage") {
              fail(options.retry);
              state.user = "alex";
              return { signedIn: true };
            }
            if (command === "pending_email_sign_in")
              return options.pendingEmail
                ? { email: options.pendingEmail }
                : null;
            if (command === "profile_events") {
              const link = control.link;
              control.link = null;
              return link;
            }
            if (command === "plugin:dialog|open") return options.pick ?? null;
            if (command === "open_web_link") {
              if (options.browser === false) throw new Error("problem:other");
              return null;
            }
            if (command === "plugin_update_status")
              return {
                bundledVersion: "1.0.0",
                hosts: (["claude", "codex"] as const).map((host) => ({
                  host,
                  status: options.plugins?.[host] ?? "not_installed",
                  installedVersion: null,
                })),
                ...(control.signOuts.length && { signOuts: control.signOuts }),
              };
            if (command === "plugin_connection_attention") {
              if (args.reportedNotice) {
                if (args.reportedNotice === control.signOutNotice)
                  control.signOutNotice = "";
                return null;
              }
              return control.signOutNotice && control.signOuts.length
                ? {
                    signOuts: {
                      id: control.signOutNotice,
                      hosts: control.signOuts,
                    },
                  }
                : null;
            }
            if (command === "dismiss_assistant_sign_out") {
              control.signOuts = control.signOuts.filter(
                (host) => host !== args.host,
              );
              return null;
            }
            if (command === "install_orka_plugin") {
              const host = args.host as "claude" | "codex";
              const status = options.install?.[host] ?? "installed";
              if (status === "problem") throw new Error("problem:other");
              return { host, status, installedVersion: "1.0.0" };
            }
            if (command === "onboarding_command") {
              const input = (args.input ?? {}) as Record<string, unknown>;
              const held = options.hold?.indexOf(
                args.action === "discover" && typeof input.path === "string"
                  ? "discover-folder"
                  : String(args.action),
              );
              if (held !== undefined && held >= 0) {
                options.hold!.splice(held, 1);
                await new Promise<void>((resume) => control.held.push(resume));
              }
              if (args.action === "discover") {
                const found =
                  typeof input.path === "string"
                    ? options.folders?.[input.path]
                    : options.discover;
                if (found === "pending") await new Promise(() => {});
                if (found === null) throw new Error("problem:other");
                if (typeof input.path !== "string" && options.partial)
                  return { projects: found ?? [], [options.partial]: true };
                return { projects: found ?? [] };
              }
              if (
                args.action === "check-discovered-folders" &&
                options.checks
              ) {
                const checks = options.checks;
                const asHistory = (input.historyPaths ?? []) as string[];
                return Object.fromEntries(
                  (input.paths as string[]).map((path) => {
                    const found = path in checks ? checks[path] : true;
                    return [
                      path,
                      found === "history"
                        ? asHistory.includes(path)
                          ? null
                          : true
                        : found,
                    ];
                  }),
                );
              }
              if (args.action === "default-folder")
                return { path: "/Users/alex/Developer" };
              if (args.action === "create-folder")
                return options.create
                  ? { problem: options.create }
                  : { path: `${String(input.parent)}/${String(input.name)}` };
              if (args.action === "folder-access") {
                fail(options.access);
                return { ok: true };
              }
              if (args.action === "review") {
                fail(options.review);
                return { matches: {}, catalog: [], ...options.reviewed };
              }
              if (args.action === "batch-sync") {
                const channel = args.onConnectionConfirmed as
                  { onmessage: (confirmed: boolean) => void } | undefined;
                if (channel) control.connected = () => channel.onmessage(true);
                if (!options.sync || !state.onboarding)
                  await new Promise(() => {});
                else {
                  Object.assign(state.onboarding.draft as object, options.sync);
                  keep();
                  return state.onboarding.draft;
                }
              }
              if (args.action === "progress")
                return { ...state.onboarding?.draft, ...options.job };
              if (args.action === "adjust") {
                if (!state.onboarding) return {};
                Object.assign(state.onboarding.draft as object, input);
                keep();
                return state.onboarding.draft;
              }
              if (args.action === "agents")
                return {
                  hosted: {
                    offered: ["claude", "codex"],
                    address: "https://mcp.example.test/mcp",
                    connected: [],
                    expired: [],
                    ...options.hosted,
                  },
                  activity: {
                    call: false,
                    read: false,
                    write: false,
                    ...options.activity,
                  },
                };
              if (args.action === "invites")
                return {
                  email: options.team?.email ?? true,
                  batch: options.team?.batch ?? true,
                  invited: (options.team?.invited ?? []).map((entry) =>
                    typeof entry === "string"
                      ? { email: entry, projectIds: input.projectIds }
                      : entry,
                  ),
                };
              if (args.action === "invite-send") {
                const send = options.team?.send;
                if (send === "pending") await new Promise(() => {});
                if (send === "fail") throw new Error("problem:other");
                return {
                  sent: input.emails,
                  problems: [],
                  failed: [],
                  ...(send as object),
                };
              }
              if (args.action === "invite-link") {
                if (options.team?.link === null)
                  throw new Error("problem:other");
                return {
                  url: options.team?.link ?? "https://thencee.com/j/8fK2mQ4v9",
                };
              }
              if (args.action === "app-location")
                return { ok: options.location === false };
              if (args.action === "profile") {
                if (options.profile === null) throw new Error("problem:other");
                return {
                  displayName: "",
                  jobRole: null,
                  avatarUrl: null,
                  avatarData: null,
                  agents: null,
                  company: null,
                  supported: true,
                  detailsSupported: true,
                  agentsSupported: true,
                  ...options.profile,
                };
              }
              if (args.action === "save-profile") {
                fail(options.saveProfile);
                state.accountProfile = { ...input, supported: true };
                return state.accountProfile;
              }
              if (args.action === "pending-invites")
                return { supported: true, invites: options.invites ?? [] };
              if (args.action === "accept-invite") {
                fail(options.accept);
                return { id: input.projectId };
              }
              if (args.action === "checkpoint") {
                fail(options.checkpoint);
                if (state.onboarding) state.onboarding.draft = input;
                keep();
                return input;
              }
              if (args.action === "complete") {
                if (state.onboarding)
                  Object.assign(state.onboarding, {
                    active: false,
                    completed: true,
                    home: state.onboarding.draft,
                  });
                if (state.background === null) state.background = false;
                return { ok: true };
              }
              if (args.action === "background") {
                if (options.background === "pending") await never();
                if (options.background === "fail")
                  throw new Error("problem:other");
                if (options.background === "login-item")
                  return { on: false, problem: "login-item" };
                state.background = true;
                return { on: true };
              }
              if (args.action === "open-settings") return { ok: true };
              return {};
            }
            return null;
          },
        },
      });
    },
    {
      options,
      cloud,
      library: homeLibrary,
      acmeWeb: history.find((project) => project.name === "acme-web")!,
      kept: keptDraft,
    },
  );
  await page.goto("/");
}
