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
  step?: "profile" | "setup";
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
}

export type OnboardingWindow = Window & {
  onboarding2: {
    calls: [string, Record<string, unknown>][];
    options: SignedOutOptions;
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
      const control = { calls, options, link: null as string | null };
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
            if (command === "onboarding_command") {
              const input = (args.input ?? {}) as Record<string, unknown>;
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
