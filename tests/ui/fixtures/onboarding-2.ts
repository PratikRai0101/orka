import type { Page } from "@playwright/test";

export interface SignedOutOptions {
  startup?: "pending" | "failed";
  /** null keeps sign-in options loading. */
  methods?: { github?: boolean; emailCode?: boolean; password?: boolean } | null;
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
    | "sync-error";
  /** Merged over the saved onboarding draft. */
  draft?: Record<string, unknown>;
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

export type OnboardingWindow = Window & {
  onboarding2: {
    calls: [string, Record<string, unknown>][];
    options: SignedOutOptions;
    copied: string[];
    link: string | null;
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

export const cloud = "https://api.tryorca.ai";

export async function signedOut(page: Page, options: SignedOutOptions = {}) {
  await page.addInitScript(
    ({ options, cloud }) => {
      const calls: [string, Record<string, unknown>][] = [];
      const copied: string[] = [];
      const control = {
        calls,
        options,
        copied,
        link: null as string | null,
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
      const state = {
        user: options.location === undefined && !options.step ? null : "alex",
        profile: "default",
        config: options.selfHosted
          ? null
          : { apiUrl: cloud, syncMinutes: 15, mode: "cloud" },
        projects: [],
        resources: [],
        bindings: [],
        conflicts: [],
        activity: [],
        outbox: [],
        errors: [],
        sync: null,
        daemon: null,
        devices: [],
        deviceId: "onboarding-2",
        background: null,
        accountProfile: null as Record<string, unknown> | null,
        onboarding:
          options.location !== undefined || options.step
            ? {
                active: true,
                completed: false,
                draft: options.step
                  ? ({
                      step: options.step,
                      projects: [],
                      selected: [],
                      folder: "",
                      setup: options.setup,
                      ...options.draft,
                    } as Record<string, unknown>)
                  : null,
                setup: null,
                location: options.step
                  ? { ok: true, path: "/Applications/Thencee.app" }
                  : { ok: false, reason: "dmg" },
              }
            : null,
      };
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
              state.config = args.config as typeof state.config;
              return null;
            }
            if (command === "begin_sign_in") {
              fail(options.begin);
              return { pending: true };
            }
            if (command === "sign_in") {
              fail(options.complete);
              state.user = "alex";
              return { signedIn: true };
            }
            if (command === "complete_sign_in") {
              fail(options.complete);
              if (options.code && args.code && args.code !== options.code)
                throw new Error("problem:other");
              state.user = "alex";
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
              };
            if (command === "install_orka_plugin") {
              const host = args.host as "claude" | "codex";
              const status = options.install?.[host] ?? "installed";
              if (status === "problem") throw new Error("problem:other");
              return { host, status, installedVersion: "1.0.0" };
            }
            if (command === "onboarding_command") {
              const input = (args.input ?? {}) as Record<string, unknown>;
              if (args.action === "discover") {
                const found =
                  typeof input.path === "string"
                    ? options.folders?.[input.path]
                    : options.discover;
                if (found === "pending") await new Promise(() => {});
                if (found === null) throw new Error("problem:other");
                return { projects: found ?? [] };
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
                if (!options.sync || !state.onboarding)
                  await new Promise(() => {});
                else
                  return Object.assign(
                    state.onboarding.draft as object,
                    options.sync,
                  );
              }
              if (args.action === "progress")
                return { ...state.onboarding?.draft, ...options.job };
              if (args.action === "adjust")
                return state.onboarding
                  ? Object.assign(state.onboarding.draft as object, input)
                  : {};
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
                return input;
              }
              if (args.action === "complete") {
                if (state.onboarding)
                  Object.assign(state.onboarding, {
                    active: false,
                    completed: true,
                  });
                return { ok: true };
              }
              return {};
            }
            return null;
          },
        },
      });
    },
    { options, cloud },
  );
  await page.goto("/");
}
