import { expect, type Page } from "@playwright/test";
import type { PluginAccount } from "../../../apps/mac/src/components/connectors/plugin-authorization.js";
import type { PluginUpdateStatus } from "../../../apps/mac/src/components/settings/settings-plugin-updates.js";
import type { Project, ProjectSharing } from "../../../apps/mac/src/types.js";

interface UpdateStatus {
  installedVersion: string;
  update?: { version: string; notes: string; sha256: string };
  updateAudience?: "early" | "public";
  release?: { version: string; notes: string; sha256: string };
  message?: string;
  supported?: boolean;
}

export const duplicateSourceRows = [
  {
    id: "desktop",
    name: "desktop",
    path: "/Projects/desktop",
    folderState: "repository-conflict",
    remoteKey: "a".repeat(64),
  },
  {
    id: "public",
    name: "public desktop",
    path: "/Projects/website",
    folderState: "connected",
    remoteKey: "a".repeat(64),
    repository: {
      id: "1234",
      fullName: "example/desktop",
      cloneUrl: "https://github.com/example/desktop.git",
      defaultBranch: "main",
      private: false,
      revision: 1,
    },
  },
] as const;

export async function settingsFixture(
  page: Page,
  options: {
    noProjects?: boolean;
    privateCloudBulk?: boolean;
    disabledProjects?: Project[];
    openSettings?: boolean;
    websiteRole?: "owner" | "admin" | "member";
    emailInvites?: boolean;
    pendingInvites?: { email: string; expiresAt: string }[];
    failEmailInvite?: boolean;
    emailInviteError?: string;
    revokeMissing?: boolean;
    update?: UpdateStatus;
    updateError?: string;
    updateDelay?: number;
    updateInstallError?: string;
    updateInstallDelay?: number;
    pluginDelay?: number;
    pluginError?: string;
    pluginClientName?: string;
    pluginRequestId?: string;
    pluginFirstConnection?: boolean;
    pluginRemembered?: boolean;
    pluginStatusDelay?: number;
    pluginStatusError?: string;
    pluginUpdateStatusDelay?: number;
    pluginAccount?: PluginAccount | null;
    deferPluginChecks?: boolean;
    pluginSessionCount?: number;
    pluginUpdates?: {
      status: PluginUpdateStatus;
      results?: PluginUpdateStatus[];
      updateDelay?: number;
      checkError?: boolean;
      installDelay?: number;
      installError?: boolean | "unavailable";
      deferInstall?: boolean;
    };
    role?: "owner" | "admin" | "member";
    queued?: boolean;
    pendingRequests?: boolean;
    interval?: number;
    devices?: "empty" | "unavailable";
    handoffs?:
      | "empty"
      | "unsupported"
      | "unavailable"
      | {
          id: string;
          title?: string;
          source?: string;
          createdAt?: string;
          expiresAt?: string;
          includeToolCalls?: boolean;
          messageCount?: number;
          toolCallCount?: number;
          memoryCount?: number;
          url: string | null;
        }[];
    handoffsDelay?: number;
    revokeHandoffError?: string;
    loseRevokeResponse?: boolean;
    deviceRows?: {
      id: string;
      name: string;
      seen_at: string;
      hardwareFamily?: string | null;
    }[];
    localHardwareFamily?: string;
    noCachedDevices?: boolean;
    noProfile?: boolean;
    profileSupported?: boolean;
    missingPreferences?: boolean;
    memoryNewestEditWins?: boolean;
    pendingSessionFilesNotice?: boolean;
    failSessionFilesNotice?: boolean;
    failInitial?: boolean;
    cachedMembers?: boolean;
    olderService?: boolean;
    debug?: boolean;
    delay?: number;
    saveDelay?: number;
    failSharing?: boolean;
    sharingDelay?: number;
    failBackground?: boolean;
    failSnapshotAfterConfigure?: boolean;
    failSnapshotAfterSharing?: boolean;
    failRename?: boolean;
    failSourceRemoval?: boolean;
    sourceMerge?: boolean;
    repositoryRecovery?:
      | "repair"
      | "retry"
      | "matching-source"
      | "already-connected"
      | "reuse-default-connection"
      | "folder-selection";
    cancelPicker?: boolean;
    folderState?: "connected" | "reconnect" | "locate";
    sourceRows?: {
      id: string;
      name: string;
      path: string | null;
      folderState: "connected" | "reconnect" | "locate" | "repository-conflict";
      remoteKey?: string;
      removedAt?: string | null;
      mergedIntoSourceId?: string | null;
      repository?: NonNullable<Project["sources"]>[number]["repository"];
      queuedChanges?: number;
      gitRepository?: boolean;
      syncStartsAt?: string;
    }[];
    deletedProjects?: {
      id: string;
      name: string;
      role?: "owner" | "admin" | "member";
      deletedAt: string;
      purgeAfter?: string;
      lifecycleRevision?: number;
    }[];
    archivedProjects?: {
      id: string;
      name: string;
      role?: "owner" | "admin" | "member";
      archivedAt: string;
      lifecycleRevision?: number;
    }[];
    projectRestoreWindowDays?: number;
    restoreError?: string;
    failDeletionCapabilities?: boolean;
    policyFailure?: "drop" | "offline" | "conflict";
    withoutStructuredClone?: boolean;
    legacy?: boolean;
    long?: boolean;
    codexTrust?: {
      state?: "ready" | "unsupported" | "unavailable";
      folders: { sourceId: string | null; path: string; state: string }[];
      approvalResult?: string;
      approvalError?: string;
    };
  } = {},
) {
  await page.addInitScript((options) => {
    // Keep the simulated bridge's copy operation available on older renderers.
    const clone = globalThis.structuredClone;
    let recoveryChecks = 0;
    if (options.withoutStructuredClone) {
      Reflect.deleteProperty(globalThis, "structuredClone");
    }

    const policies = {
      admin: {
        memory: "write",
        session: "write",
        plan: "write",
        skill: "write",
      },
      member: {
        memory: "read",
        session: "read",
        plan: "write",
        skill: "write",
      },
    };
    const members = [
      {
        id: "owner",
        name: options.long
          ? "Morgan Taylor with a very long display name for a compact workspace"
          : "Morgan Taylor",
        email: "morgan@example.com",
        role: "owner",
      },
      { id: "admin", name: "Alex Chen", role: "admin" },
      {
        id: "member",
        name: "Jamie Rivera",
        email: "jamie@example.com",
        role: "member",
      },
    ];
    const user: string = options.role ?? "owner";
    const off = {
      memory: false,
      session: false,
      plan: false,
      skill: false,
      env: false,
    };
    const profile = {
      displayName: "Morgan Taylor",
      jobRole: "Designer",
      email: "morgan@example.com",
      avatarData: null,
      avatarUrl: null,
      detailsSupported: options.profileSupported ?? true,
      revision: "profile-1",
    };
    const requests = options.pendingRequests
      ? [
          {
            id: "pending-review",
            projectId: "one",
            author: "member",
            type: "change",
            resourceId: "review-memory",
            title: "Memory awaiting review",
            status: "pending",
            baseRevision: 1,
            policyRevision: 1,
            previewHash: "review-preview",
            createdAt: "2026-11-03T12:00:00Z",
            canReview: true,
            unread: true,
          },
        ]
      : [];
    const projects = options.noProjects
      ? []
      : [
          {
            id: "one",
            name: options.long
              ? "Orka project with a long readable name"
              : "Orka",
            role: user,
            path: "/Projects/orka",
            sources: options.sourceRows ?? [
              {
                id: "source-one",
                name: "orka",
                path:
                  options.folderState === "locate" ? null : "/Projects/orka",
                folderState: options.folderState ?? "connected",
              },
            ],
            sharing: {
              ...off,
              memory: true,
              skill: true,
              session: Boolean(options.pendingSessionFilesNotice),
            },
            lifecycleRevision: 1,
            policyRevision: 1,
            governed: true,
          },
          {
            id: "two",
            name: "Website",
            role: options.websiteRole ?? "member",
            path: null,
            sources: [
              {
                id: "source-two",
                name: "website",
                path: null,
                folderState: "locate" as const,
              },
            ],
            sharing: { ...off },
            lifecycleRevision: 1,
            policyRevision: 1,
            governed: true,
          },
        ];
    const deletedProjects = (options.deletedProjects ?? []) as any[];
    const archivedProjects = (options.archivedProjects ?? []) as any[];
    const disabledProjects = [...(options.disabledProjects ?? [])];
    const state = {
      user,
      profile: "settings-test",
      accountProfile: options.noProfile ? null : profile,
      config: {
        apiUrl: "https://test.orka",
        mode: "cloud",
        syncMinutes: options.interval ?? 15,
        selfHostedUrl: "https://selfhost.orka",
      },
      projects,
      deletedProjects,
      archivedProjects,
      resources: [],
      bindings: [],
      conflicts: [],
      activity: [],
      reviewRequests: requests,
      outbox: options.queued
        ? [{ id: "queued", project: "one", error: "Offline" }]
        : [],
      errors: [],
      sync: { online: true },
      daemon: { running: true },
      devices:
        options.devices === "unavailable" || options.noCachedDevices
          ? null
          : (options.deviceRows ??
            (options.devices === "empty"
              ? []
              : [
                  {
                    id: "mac",
                    name: "Morgan’s MacBook Pro",
                    seen_at: "2026-11-03T12:00:00Z",
                    hardwareFamily: "laptop",
                  },
                  {
                    id: "other",
                    name: "Unknown hardware",
                    seen_at: "invalid",
                    hardwareFamily: "future-family",
                  },
                ])),
      deviceId: "mac",
      localHardwareFamily: options.localHardwareFamily,
      background: options.missingPreferences ? null : true,
      memoryNewestEditWins: options.memoryNewestEditWins,
      sessionFilesNoticePending: options.pendingSessionFilesNotice ?? false,
    };
    const catalog = {
      owner: user === "owner",
      role: user,
      governed: true,
      policyRevision: 1,
      rolePolicies: options.legacy ? null : clone(policies),
      members,
      ...(options.pendingInvites
        ? { pendingInvites: clone(options.pendingInvites) }
        : {}),
      policy: {
        instructions: { mode: "suggest", create: "suggest", canShare: false },
        memory: { mode: "read", create: "hidden", canShare: false },
      },
      memberRules: [],
      resourceRules: [],
      resourceCount: 0,
      requests,
    };
    if (options.cachedMembers)
      Object.assign(state, {
        governance: [{ projectId: "one", catalog: { members, access: {} } }],
      });
    let allowMcpRead = true;
    const calls: { command: string; args: any }[] = [];
    const operations = new Map<string, unknown>();
    let failedSharing = false,
      failedBackground = false,
      failedSnapshot = false,
      failedRename = false,
      policyFailed = false;
    let finishPluginInstall = () => {};
    const pendingPluginInstall = options.pluginUpdates?.deferInstall
      ? new Promise<void>((resolve) => {
          finishPluginInstall = resolve;
        })
      : undefined;
    type PluginCheck = "connection" | "plugins";
    const pluginChecks = new Map<PluginCheck, Promise<void>>();
    const finishPluginChecks = new Map<PluginCheck, () => void>();
    const deferPluginCheck = (check: PluginCheck) => {
      pluginChecks.set(
        check,
        new Promise<void>((resolve) => finishPluginChecks.set(check, resolve)),
      );
    };
    if (options.deferPluginChecks) {
      deferPluginCheck("connection");
      deferPluginCheck("plugins");
    }
    const controls = {
      codexTrust: options.codexTrust,
      restoreError: options.restoreError ?? "",
      failDeletionCapabilities: options.failDeletionCapabilities ?? false,
      failRefresh: options.failInitial ?? false,
      failService: false,
      failSwitch: false,
      policyFailure: options.policyFailure ?? "",
      delay: options.delay ?? 0,
      update: options.update ?? { installedVersion: "0.3.0" },
      updateError: options.updateError ?? "",
      updateDelay: options.updateDelay ?? 0,
      pluginCallback: "",
      pluginRequestId: options.pluginRequestId ?? "",
      pluginFirstConnection: options.pluginFirstConnection ?? false,
      pluginReconnectNotice: "",
      pluginState: "not_linked",
      pluginError: options.pluginError ?? "",
      pluginStatusDelay: options.pluginStatusDelay ?? 0,
      pluginSessionCount: options.pluginSessionCount ?? 1,
      pluginStatusError: options.pluginStatusError ?? "",
      pluginUpdateStatus: options.pluginUpdates?.status ?? {
        bundledVersion: "0.3.3",
        hosts: [
          { host: "codex", status: "not_installed", installedVersion: null },
          { host: "claude", status: "not_installed", installedVersion: null },
        ],
      },
      pluginUpdateCheckError: options.pluginUpdates?.checkError ?? false,
      pluginUpdateResults: options.pluginUpdates?.results ?? [],
      pluginInstallError: options.pluginUpdates?.installError ?? false,
      finishPluginInstall,
      deferPluginCheck,
      finishPluginCheck: (check: PluginCheck) => {
        finishPluginChecks.get(check)?.();
        finishPluginChecks.delete(check);
        pluginChecks.delete(check);
      },
      handoffs: Array.isArray(options.handoffs)
        ? clone(options.handoffs)
        : options.handoffs === "empty"
          ? []
          : [
              {
                id: "11111111-1111-4111-8111-111111111111",
                title: "Investigate webhook retry backoff",
                source: "claude",
                createdAt: "2026-11-24T09:30:00Z",
                expiresAt: "2026-12-01T09:30:00Z",
                includeToolCalls: true,
                messageCount: 14,
                toolCallCount: 5,
                memoryCount: 2,
                url: null,
              },
              {
                id: "22222222-2222-4222-8222-222222222222",
                title: "Refactor session pagination",
                source: "codex",
                createdAt: "2026-11-25T14:00:00Z",
                expiresAt: "2026-12-02T14:00:00Z",
                includeToolCalls: false,
                messageCount: 8,
                toolCallCount: 0,
                memoryCount: 1,
                url: null,
              },
            ],
      handoffsSupported: options.handoffs !== "unsupported",
      handoffsError: options.handoffs === "unavailable",
      handoffsDelay: options.handoffsDelay ?? 0,
      revokeHandoffError: options.revokeHandoffError ?? "",
    };
    const wait = (ms: number) =>
      new Promise((resolve) => setTimeout(resolve, ms));
    const callbacks = new Map<number, (event: unknown) => void>();
    const events = new Map<string, number>();
    Object.assign(window, {
      __TAURI_EVENT_PLUGIN_INTERNALS__: {
        unregisterListener: (event: string) => events.delete(event),
      },
      settingsEmit: (event: string, payload: unknown) =>
        callbacks.get(events.get(event)!)?.({ event, payload }),
      settingsState: state,
      settingsCatalog: catalog,
      settingsProfile: profile,
      settingsCalls: calls,
      settingsControls: controls,
      isTauri: true,
      __TAURI_INTERNALS__: {
        transformCallback: (callback: (event: unknown) => void) => {
          const id = callbacks.size + 1;
          callbacks.set(id, callback);
          return id;
        },
        unregisterCallback: () => {},
        invoke: async (command: string, args: any = {}) => {
          if (command === "snapshot") {
            if (
              options.failSnapshotAfterConfigure &&
              !failedSnapshot &&
              calls.some((call) => call.command === "configure")
            ) {
              failedSnapshot = true;
              throw new Error("Workspace refresh unavailable");
            }
            if (
              options.failSnapshotAfterSharing &&
              calls.some((call) => call.args.action === "sharing-kind")
            )
              throw new Error("Workspace refresh unavailable");
            return clone({
              ...state,
              inactive: [...archivedProjects, ...deletedProjects],
              managedProjects: [
                ...projects,
                ...archivedProjects,
                ...deletedProjects,
                ...disabledProjects.map((item) => ({ ...item, hidden: true })),
              ],
            });
          }
          if (command === "sync_progress")
            return { user: state.user, progress: null };
          calls.push({ command, args: clone(args) });
          if (command === "profile_events") {
            const callback = controls.pluginCallback;
            controls.pluginCallback = "";
            return callback || null;
          }
          if (command === "plugin_connection_attention") {
            if (
              args.allowPrompt &&
              controls.pluginFirstConnection &&
              controls.pluginRequestId
            )
              return { requestId: controls.pluginRequestId };
            if (args.reportedNotice) {
              controls.pluginReconnectNotice = "";
              return null;
            }
            if (controls.pluginReconnectNotice) {
              return {
                reconnect: {
                  id: "fixture-connection",
                  name: controls.pluginReconnectNotice,
                },
              };
            }
            return null;
          }
          if (command === "plugin_connection_requests")
            return controls.pluginRequestId
              ? [{ requestId: controls.pluginRequestId }]
              : [];
          if (command === "plugin_authorization") {
            await wait(options.pluginDelay ?? 0);
            if (controls.pluginError) throw new Error(controls.pluginError);
            if (
              args.operation !== "revoke" &&
              args.input.requestId !== controls.pluginRequestId
            )
              return null;
            if (args.operation === "preview") {
              if (args.input.automatic) controls.pluginFirstConnection = false;
              return {
                requestId: "fixture-request",
                account: {
                  id: state.user,
                  email: profile.email,
                  displayName: profile.displayName,
                },
                serviceOrigin: state.config.apiUrl,
                client: {
                  id: "fixture-assistant",
                  name: options.pluginClientName ?? "Fixture Assistant",
                },
                scopes: [
                  "orka.read",
                  "orka.write",
                  "orka.manage",
                  "orka.open_session",
                  "orka.inbox",
                ],
                permissionDescriptions: [
                  "Read local and shared project context.",
                  "Share content, install skills, edit memories and plans, and retry or repair sync.",
                  "Manage project permissions and review requests.",
                  "Open selected sessions in Codex or Claude.",
                  "Read your Private Cloud and team inbox messages. Write access also allows sending and managing messages.",
                ],
                expiresAt: new Date(Date.now() + 60000).toISOString(),
                verified: options.pluginRemembered,
              };
            }
            if (args.operation === "approve") controls.pluginState = "linked";
            if (args.operation === "revoke")
              controls.pluginState =
                controls.pluginState === "idle"
                  ? "not_linked"
                  : "reconnect_required";
            controls.pluginRequestId = "";
            return {
              [args.operation === "approve" ? "approved" : "cancelled"]: true,
            };
          }
          if (command === "plugin_connection_status") {
            const result = {
              state:
                options.pluginAccount === null
                  ? "signed_out"
                  : controls.pluginRequestId
                    ? "pending"
                    : controls.pluginState === "idle"
                      ? "not_linked"
                      : controls.pluginState,
              account:
                options.pluginAccount === undefined
                  ? {
                      id: state.user,
                      email: profile.email,
                      displayName: profile.displayName,
                    }
                  : options.pluginAccount,
              serviceOrigin: state.config.apiUrl,
              connections: controls.pluginRequestId
                ? [
                    {
                      id: "fixture-pending",
                      client: {
                        id: "fixture-assistant",
                        name: options.pluginClientName ?? "Fixture Assistant",
                      },
                      state: "pending",
                      requestId: controls.pluginRequestId,
                    },
                  ]
                : controls.pluginState === "not_linked"
                  ? []
                  : [
                      {
                        id: "fixture-connection",
                        client: {
                          id: "fixture-assistant",
                          name: options.pluginClientName ?? "Fixture Assistant",
                        },
                        scopes: [
                          "orka.read",
                          "orka.write",
                          "orka.manage",
                          "orka.open_session",
                        ],
                        state:
                          controls.pluginState === "linked"
                            ? "approved"
                            : controls.pluginState === "idle"
                              ? "idle"
                              : "reconnect_required",
                        connectedAt: null,
                        remembered: options.pluginRemembered,
                        sessionCount:
                          controls.pluginState === "idle"
                            ? 0
                            : controls.pluginSessionCount,
                      },
                    ],
              pendingCount: controls.pluginRequestId ? 1 : 0,
              reason:
                options.pluginAccount === null
                  ? "Sign in to Orka desktop, then reconnect the connector in your assistant."
                  : controls.pluginRequestId
                    ? "Review the request below to allow access."
                    : controls.pluginState === "linked"
                      ? null
                      : controls.pluginState === "idle"
                        ? "No active assistant sessions. Saved access resumes when the assistant connects."
                        : "Reconnect the Orka connector in your assistant, then approve the new session in Orka.",
              reconnectRequired: controls.pluginState === "reconnect_required",
            };
            await pluginChecks.get("connection");
            await wait(controls.pluginStatusDelay);
            if (controls.pluginStatusError)
              throw new Error(controls.pluginStatusError);
            return result;
          }
          if (command === "plugin_update_status") {
            await pluginChecks.get("plugins");
            await wait(options.pluginUpdateStatusDelay ?? 0);
            if (controls.pluginUpdateCheckError) {
              controls.pluginUpdateCheckError = false;
              throw "Plugin status unavailable";
            }
            return clone(controls.pluginUpdateStatus);
          }
          if (command === "update_orka_plugins") {
            await wait(options.pluginUpdates?.updateDelay ?? 0);
            controls.pluginUpdateStatus =
              controls.pluginUpdateResults.shift() ??
              controls.pluginUpdateStatus;
            return clone(controls.pluginUpdateStatus);
          }
          if (command === "install_orka_plugin") {
            await wait(options.pluginUpdates?.installDelay ?? 0);
            await pendingPluginInstall;
            if (controls.pluginInstallError) {
              const failure = controls.pluginInstallError;
              controls.pluginInstallError = false;
              if (failure === "unavailable") {
                return {
                  host: args.host,
                  status: "unavailable",
                  installedVersion: null,
                };
              }
              throw "Plugin installation failed";
            }
            const report = controls.pluginUpdateStatus;
            const installed = {
              host: args.host,
              status: "installed" as const,
              installedVersion: report.bundledVersion,
            };
            report.hosts = report.hosts.map((entry) =>
              entry.host === args.host
                ? { ...installed, status: "up_to_date" }
                : entry,
            );
            return clone(installed);
          }
          if (command === "update_status") {
            const update = clone(controls.update);
            const error = controls.updateError;
            await wait(controls.updateDelay);
            if (error) throw error;
            return update;
          }
          if (command === "update_install") {
            await wait(options.updateInstallDelay ?? 0);
            if (options.updateInstallError) throw options.updateInstallError;
          }
          if (command === "plugin:event|listen") {
            events.set(args.event, args.handler);
            return args.handler;
          }
          if (command === "plugin:dialog|open")
            return options.cancelPicker ? null : "/Projects/website";
          if (command.startsWith("plugin:")) return null;
          if (
            command === "scan_project_folders" &&
            options.repositoryRecovery === "folder-selection"
          )
            return [
              { name: "desktop", path: "/Projects/desktop" },
              { name: "docs", path: "/Projects/docs" },
            ];
          if (command === "repository_command" && options.repositoryRecovery) {
            const { action, input } = args;
            if (action === "capabilities")
              return { enabled: true, recovery: true };
            if (action === "jobs") return [];
            if (action === "status") return { connected: true };
            if (action === "access-status") return { state: "ready" };
            if (action === "review-source-folders")
              return input.paths.map((path: string) => ({
                path,
                state: path === "/Projects/desktop" ? "verify" : "new",
              }));
            if (action === "connect-source-folder") {
              if (
                options.repositoryRecovery === "folder-selection" &&
                input.path === "/Projects/desktop" &&
                !input.separateOnUnavailable
              )
                throw new Error(
                  "Choose the checkout that matches the saved repository.",
                );
              const project = projects.find((p) => p.id === input.projectId)!;
              const source = project.sources.find(
                (s) => s.id === input.sourceId,
              );
              if (source)
                Object.assign(source, {
                  path: input.path,
                  folderState: "connected",
                });
              return true;
            }
            if (action === "verify-source-folder") {
              if (
                options.repositoryRecovery === "retry" &&
                recoveryChecks++ === 0
              )
                return { state: "unavailable", reason: "retry" };
              if (options.repositoryRecovery === "matching-source")
                return {
                  state: "different",
                  matchingSource: { id: "public", name: "public desktop" },
                };
              if (
                (options.repositoryRecovery === "already-connected" &&
                  input.path === "/Projects/website") ||
                (options.repositoryRecovery === "reuse-default-connection" &&
                  input.path === "/Projects/desktop")
              )
                return {
                  state: "verified",
                  alreadyConnected: {
                    id: "public",
                    name: "public desktop",
                    path: "/Projects/website",
                  },
                };
              if (!input.previousRemote) return { state: "needs-owner" };
              return {
                state: "repairable",
                repository: { id: "1234", fullName: "example/desktop" },
                expectedRemoteKey: "a".repeat(64),
                expectedRevision: 0,
              };
            }
            if (action === "repair-source-folder") {
              const source = projects
                .find((p) => p.id === input.projectId)
                ?.sources.find((s) => s.id === input.sourceId);
              if (!source) throw new Error("Source not found");
              Object.assign(source, {
                path: input.path,
                folderState: "connected",
              });
              return { state: "connected" };
            }
          }
          if (command === "list_handoffs") {
            await wait(controls.handoffsDelay);
            if (controls.handoffsError) {
              controls.handoffsError = false;
              throw new Error("Couldn’t reach your Orka service.");
            }
            if (!controls.handoffsSupported)
              return { supported: false, handoffs: [] };
            return {
              supported: true,
              handoffs: clone(controls.handoffs),
            };
          }
          if (command === "revoke_handoff") {
            if (controls.revokeHandoffError) {
              const message = controls.revokeHandoffError;
              controls.revokeHandoffError = "";
              throw new Error(message);
            }
            controls.handoffs = controls.handoffs.filter(
              (item: { id: string }) => item.id !== args.id,
            );
            if (options.loseRevokeResponse)
              throw new Error("Connection interrupted");
            return { id: args.id, revoked: true };
          }
          if (command === "auth_capabilities") {
            if (controls.failService)
              throw new Error("This service is unavailable. Try again.");
            return {
              auth: { password: true, github: true, magicLink: true },
              ...(options.privateCloudBulk && { privateCloudBulk: 1 }),
            };
          }
          if (command === "settings_command") {
            if (args.action === "acknowledge-session-files-notice") {
              if (
                options.failSessionFilesNotice ||
                args.context?.user !== state.user ||
                args.context?.service !== state.config.apiUrl
              )
                throw new Error("Couldn’t save the notice");
              state.sessionFilesNoticePending = false;
              return null;
            }
            if (args.action === "private-cloud-settings")
              return { allowMcpRead };
            if (args.action === "set-private-mcp-access") {
              allowMcpRead = args.input.allowMcpRead;
              return { allowMcpRead };
            }
            if (args.action === "save-all-private-cloud")
              return { saved: 3, skipped: 2, failed: 0, scanErrors: 0 };
            if (args.action === "memory-newest-edit-wins") {
              state.memoryNewestEditWins = args.input.enabled;
              return null;
            }
            if (args.action === "codex-trust")
              return controls.codexTrust
                ? {
                    state: controls.codexTrust.state ?? "ready",
                    folders: controls.codexTrust.folders.map((folder) => ({
                      ...folder,
                      folderToken: `snapshot:${folder.sourceId}`,
                    })),
                  }
                : { state: "unavailable", folders: [] };
            if (args.action === "open-codex-source") return null;
            if (args.action === "approve-codex-hooks") {
              await wait(controls.delay);
              const trust = controls.codexTrust!;
              if (trust.approvalError) throw new Error(trust.approvalError);
              const state = trust.approvalResult ?? "trusted";
              for (const folder of trust.folders)
                if ((folder.sourceId ?? "") === args.input.sourceId)
                  folder.state = state;
              return { state };
            }
            if (args.action === "capabilities")
              return options.olderService
                ? {}
                : {
                    rolePolicies: 1,
                    policyOperations: 1,
                    sourcesRemoval: 1,
                    ...(options.sourceMerge ? { sourcesMerge: 1 } : {}),
                    sourceRemoteKey: 1,
                  };
            await wait(controls.delay);
            if (options.devices === "unavailable" || controls.failRefresh)
              throw new Error("Service unavailable");
            return clone(
              options.noCachedDevices
                ? (options.deviceRows ?? [])
                : state.devices,
            );
          }
          if (command === "onboarding_command") {
            if (args.action === "profile") {
              await wait(controls.delay);
              if (controls.failRefresh) throw new Error("Profile unavailable");
              return { ...profile };
            }
            if (args.action === "save-settings-profile") {
              await wait(options.saveDelay ?? 0);
              if (!args.input.displayName.trim())
                throw new Error("Enter a name of up to 80 characters");
              if (args.input.expectedRevision !== profile.revision)
                throw new Error(
                  "409: Profile changed; review the latest values",
                );
              Object.assign(profile, args.input);
              profile.revision += "-saved";
              state.accountProfile = { ...profile };
              return { ...profile };
            }
            return {};
          }
          if (command === "governance_command") {
            if (args.action === "catalog") {
              const result = clone(catalog);
              if (args.input.projectId === "two") {
                result.owner = false;
                result.role = "member";
                result.rolePolicies = clone(policies);
                result.rolePolicies.member.memory = "none";
              }
              await wait(controls.delay);
              if (controls.failRefresh) throw new Error("Members unavailable");
              return result;
            }
            if (args.action === "role-policy")
              return {
                policies: clone(catalog.rolePolicies),
                policyRevision: catalog.policyRevision,
              };
            if (args.action === "policy-operation")
              return operations.has(args.input.operationId)
                ? {
                    status: "committed",
                    ...(operations.get(args.input.operationId) as object),
                  }
                : { status: "not_found" };
            if (args.action === "save-role-policy") {
              const authorizedAtSubmission = catalog.role === "owner";
              await wait(options.saveDelay ?? 0);
              if (controls.policyFailure === "conflict" && !policyFailed) {
                policyFailed = true;
                catalog.policyRevision++;
                catalog.rolePolicies!.admin.skill = "read";
                throw new Error(
                  "409: Permissions changed; review latest values",
                );
              }
              if (controls.policyFailure === "offline") {
                throw new Error("Service unavailable");
              }
              if (!authorizedAtSubmission)
                throw new Error("403: Only the Owner can change role policies");
              const result = {
                operationId: args.input.operationId,
                policies: clone(args.input.policies),
                policyRevision: catalog.policyRevision + 1,
              };
              if (!operations.has(args.input.operationId)) {
                catalog.rolePolicies = result.policies;
                catalog.policyRevision = result.policyRevision;
                operations.set(args.input.operationId, result);
              }
              if (controls.policyFailure === "drop" && !policyFailed) {
                policyFailed = true;
                throw new Error("Response lost");
              }
              return operations.get(args.input.operationId);
            }
            if (args.action === "migration-preview")
              return {
                migrationHash: "a".repeat(64),
                proposed: policies,
                policyRevision: catalog.policyRevision,
                previous: {
                  project: { governed: true, policy: catalog.policy },
                  members: [{ user_id: "member", role: "member" }],
                  memberRules: [],
                  resourceRules: [],
                  pending: [],
                },
              };
            if (args.action === "member-role") {
              members.find((member) => member.id === args.input.userId)!.role =
                args.input.role;
              catalog.policyRevision++;
              return { ok: true };
            }
            if (args.action === "remove-member") {
              catalog.members = catalog.members.filter(
                (member) => member.id !== args.input.userId,
              );
              catalog.policyRevision++;
              return { ok: true };
            }
            return {};
          }
          if (
            command === "cloud_action" &&
            args.action === "invite-capabilities"
          )
            return { email: options.emailInvites ?? false };
          if (
            command === "cloud_action" &&
            args.action === "invite" &&
            args.input?.email
          ) {
            if (options.failEmailInvite)
              throw new Error(
                "Invitation email could not be sent. Try again or use a joining link.",
              );
            if (options.emailInviteError) throw options.emailInviteError;
            catalog.pendingInvites = [
              ...(catalog.pendingInvites ?? []).filter(
                (invite) => invite.email !== args.input.email,
              ),
              {
                email: args.input.email,
                expiresAt: new Date(Date.now() + 86400000).toISOString(),
              },
            ];
            return { sent: true, email: args.input.email };
          }
          if (command === "cloud_action" && args.action === "revoke-invite") {
            if (options.revokeMissing) throw "404: Not found";
            catalog.pendingInvites = (catalog.pendingInvites ?? []).filter(
              (invite) => invite.email !== args.input.email,
            );
            return { email: args.input.email, revoked: 1 };
          }
          if (command === "cloud_action" && args.action === "invite")
            return {
              token: "join-once",
              url: "https://test.orka/join/join-once",
            };
          if (command === "project_command") {
            const restoreWindowDays = options.projectRestoreWindowDays ?? 7;
            if (args.action === "capabilities") {
              if (controls.failDeletionCapabilities) throw new Error("Offline");
              return {
                softDelete: options.olderService ? 0 : 1,
                projectRestoreWindowDays: restoreWindowDays,
              };
            }
            if (args.action === "list") return { projects: clone(projects) };
            if (args.action === "show") {
              const index = disabledProjects.findIndex(
                (item) => item.id === args.input.projectId,
              );
              if (index < 0) throw new Error("Project not found");
              const [shown] = disabledProjects.splice(index, 1);
              projects.push({
                ...shown,
                hidden: false,
              } as (typeof projects)[number]);
              return { ok: true };
            }
            const project = (projects.find(
              (project) => project.id === args.input.projectId,
            ) ??
              deletedProjects.find(
                (project) => project.id === args.input.projectId,
              ) ??
              archivedProjects.find(
                (project) => project.id === args.input.projectId,
              ))! as any;
            if (args.action === "merge-source") {
              const source = project.sources.find(
                (item: { id: string }) => item.id === args.input.sourceId,
              );
              if (!source) throw new Error("Source not found");
              source.mergedIntoSourceId = args.input.targetSourceId;
              return {
                sourceId: source.id,
                mergedIntoSourceId: args.input.targetSourceId,
              };
            }
            if (args.action === "delete" || args.action === "purge") {
              const deletedAt = "2026-01-01T00:00:00Z";
              const purgeAfter = new Date(
                Date.parse(deletedAt) + restoreWindowDays * 86400_000,
              ).toISOString();
              if (options.queued)
                throw new Error(
                  "Sync queued changes and finish pending ENV publications before deleting this project",
                );
              if (args.input.confirmation !== project.name)
                throw new Error("Type the project name to confirm deletion");
              if (args.action === "delete") {
                projects.splice(
                  projects.findIndex(
                    (item) => item.id === args.input.projectId,
                  ),
                  1,
                );
                deletedProjects.push({
                  ...project,
                  deletedAt,
                  purgeAfter,
                });
              } else {
                deletedProjects.splice(
                  deletedProjects.findIndex(
                    (item) => item.id === args.input.projectId,
                  ),
                  1,
                );
              }
              return {
                ok: true,
                purgeAfter: args.action === "delete" ? purgeAfter : null,
              };
            }
            if (args.action === "leave") {
              if (options.queued)
                throw new Error(
                  "Sync queued changes and finish pending ENV publications before leaving this project",
                );
              Object.assign(project, {
                revoked: true,
                detachedAt: "2026-01-01T00:00:00Z",
              });
              return { ok: true };
            }
            if (args.action === "archive") {
              archivedProjects.push({
                ...project,
                archivedAt: "2026-01-01T00:00:00Z",
                lifecycleRevision: (project.lifecycleRevision ?? 0) + 1,
              });
              projects.splice(
                projects.findIndex((item) => item.id === args.input.projectId),
                1,
              );
              return { ok: true };
            }
            if (args.action === "restore") {
              if (controls.restoreError) throw new Error(controls.restoreError);
              const bucket = deletedProjects.some(
                (item) => item.id === args.input.projectId,
              )
                ? deletedProjects
                : archivedProjects;
              const index = bucket.findIndex(
                (item) => item.id === args.input.projectId,
              );
              if (index >= 0) {
                const restored = bucket.splice(index, 1)[0];
                delete restored.deletedAt;
                delete restored.purgeAfter;
                delete restored.archivedAt;
                projects.push(restored as (typeof projects)[number]);
              }
              return { ok: true };
            }
            if (args.action === "rename") {
              if (options.failRename && !failedRename) {
                failedRename = true;
                throw new Error("Service unavailable. Try again.");
              }
              project.name = args.input.name;
              project.lifecycleRevision++;
            }
            if (args.action === "reset-source-remote") {
              const source = project.sources.find(
                (source: { id: string }) => source.id === args.input.sourceId,
              );
              if (!source) throw new Error("Source not found");
              Object.assign(source, {
                remoteKey: null,
                folderState: "connected",
              });
            }
            if (args.action === "remove-source") {
              if (options.failSourceRemoval)
                throw new Error("Service unavailable. Try again.");
              const source = project.sources.find(
                (source: { id: string }) => source.id === args.input.sourceId,
              )!;
              Object.assign(source, {
                removedAt: "2026-11-13T00:00:00Z",
                path: null,
              });
            }
            if (args.action === "local_name")
              Object.assign(project, { localName: args.input.name });
            if (args.action === "sharing" || args.action === "sharing-kind") {
              if (options.sharingDelay)
                await new Promise((resolve) =>
                  setTimeout(resolve, options.sharingDelay),
                );
              if (options.failSharing && !failedSharing) {
                failedSharing = true;
                throw new Error("Sync is busy. Try again.");
              }
              if (args.action === "sharing-kind") {
                project.sharing[args.input.kind as keyof ProjectSharing] =
                  args.input.enabled;
                return clone({ sharing: project.sharing });
              }
              project.sharing = args.input.sharing;
            }
          }
          if (command === "configure") state.config = args.config;
          if (command === "background_agent") {
            if (options.failBackground && !failedBackground) {
              failedBackground = true;
              throw new Error("Couldn’t change startup. Try again.");
            }
            state.background = args.enabled;
          }
          if (command === "connect_project_sources") {
            const project = projects.find((project) => project.id === args.id)!;
            project.path = args.paths[0];
            const source =
              project.sources.find((source) => source.id === args.sourceId) ??
              project.sources[0];
            source.path = args.paths[0];
            source.folderState = "connected";
          }
          if (command === "disconnect_project_source") {
            const project = projects.find((project) => project.id === args.id)!;
            project.sources.find(
              (source) => source.id === args.sourceId,
            )!.path = null;
            project.path = null;
          }
          if (command === "disconnect_project")
            projects.find((project) => project.id === args.id)!.path = null;
          if (command === "start_source_sync") {
            const project = projects.find((project) => project.id === args.id)!;
            const source = project.sources.find(
              (source) => source.id === args.sourceId,
            ) as { syncStartsAt?: string | null } | undefined;
            if (source) source.syncStartsAt = null;
          }
          if (command === "switch_service") {
            if (controls.failSwitch)
              throw new Error("Service changed during validation. Try again.");
            state.config = args.config;
            state.user = "";
          }
          if (command === "sign_out") state.user = "";
          return {};
        },
      },
    });
  }, options);
  await page.goto(options.debug ? "/?skullet-debug" : "/");
  const settings = page.getByRole("region", { name: "Settings", exact: true });
  if (options.openSettings === false) return settings;
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await expect(settings).toBeVisible();
  if (!options.noProjects)
    await settings
      .getByRole("button", { name: "General", exact: true })
      .click();
  return settings;
}
export const settingsCalls = (page: Page) =>
  page.evaluate(
    () => (window as any).settingsCalls as { command: string; args: any }[],
  );
