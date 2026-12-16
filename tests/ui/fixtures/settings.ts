import { expect, type Page } from "../support/test.js";
import type { PluginAccount } from "../../../apps/mac/src/components/connectors/plugin-authorization.js";
import type { HostedConnection } from "../../../apps/mac/src/components/settings/settings-hosted-connections.js";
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

export const coveringSource = {
  id: "team",
  name: "team",
  path: "/Projects/team",
  folderState: "connected",
} as const;

export async function settingsFixture(
  page: Page,
  options: {
    noProjects?: boolean;
    privateCloudBulk?: boolean;
    automaticCapture?: { enabled: boolean; noticed: boolean };
    /** The service keeps Only me items in projects and offers the Owner switch. */
    oneSpace?: boolean;
    /** The service refuses the Owner's Only me saving change. */
    refusePrivateSaving?: boolean;
    /** Why Save all as Only me skipped some sessions on this service. */
    privateCloudServiceUpdate?: string;
    accountPreferences?: boolean;
    analyticsOptOut?: boolean;
    failAnalyticsSave?: boolean;
    disabledProjects?: Project[];
    openSettings?: boolean;
    websiteRole?: "owner" | "admin" | "member";
    emailInvites?: boolean;
    /** An invite without an email was made as a link. */
    pendingInvites?: {
      email?: string;
      expiresAt: string;
      knowledgeRole?: "contributor" | "consumer" | null;
    }[];
    /** The service offers knowledge roles, and project one uses them or not yet. */
    knowledgeRoles?: "unconverted" | "converted";
    /** Rules the Owner set on single items in project one. */
    resourceRules?: {
      resourceId: string;
      userId: string;
      rule: { mode: "hidden" | "read" | "suggest" | "publish" };
    }[];
    /** Fourteen more Admins and Members. */
    manySeats?: boolean;
    failEmailInvite?: boolean;
    failInviteCapabilities?: boolean;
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
    /** Holds member list answers until the test calls `settingsControls.finishCatalog()`. */
    deferCatalog?: boolean;
    pluginSessionCount?: number;
    pluginUpdates?: {
      status: PluginUpdateStatus;
      results?: PluginUpdateStatus[];
      updateDelay?: number;
      checkError?: boolean;
      installDelay?: number;
      installError?: boolean | "unavailable" | { message: string };
      installKept?: string[];
      deferInstall?: boolean;
      removeDelay?: number;
      removeError?: boolean | string;
      removeKept?: string[];
      removeMessage?: string;
      removeConnector?: boolean;
      afterRemoveError?: PluginUpdateStatus["hosts"][number];
    };
    /** The assistants a sign-out or a service switch leaves to the person. */
    pluginSignOutsLeft?: PluginUpdateStatus["signOuts"];
    /** The service offers Hosted MCP and lists the account's connections. */
    hostedConnections?: {
      connections?: HostedConnection[];
      projectsWithHostedMcpOff?: string[];
      manageUrl?: string | null;
      /** The first read fails with this error. */
      error?: string;
      /** Reads wait for `settingsControls.finishHostedConnections()`. */
      defer?: boolean;
    };
    role?: "owner" | "admin" | "member";
    queued?: boolean;
    pendingRequests?: boolean;
    interval?: number;
    intervalMigrated?: boolean;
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
      | "owner-verification"
      | "matching-source"
      | "remote-mismatch"
      | "already-connected"
      | "reuse-default-connection"
      | "folder-selection"
      | "folder-overlap"
      | "folder-overlap-after-review";
    memberRemoteMismatches?: boolean;
    failFolderReviewAfterFirst?: boolean;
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
    /** The first check of a policy operation fails, or finds no record yet. */
    operationCheck?: "offline" | "not_found";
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
    const overlapMode =
      options.repositoryRecovery === "folder-overlap" ||
      options.repositoryRecovery === "folder-overlap-after-review";
    const coveredPath = "/Projects/team/notes-app";
    const coveredMessage =
      "A connected source folder already covers this location";
    let folderCovered = options.repositoryRecovery === "folder-overlap";
    let folderReviews = 0;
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
        ...(options.memberRemoteMismatches && {
          remoteMismatches: [
            {
              sourceId: "desktop",
              sourceName: "desktop",
              checkoutRemote: "member/fork",
            },
          ],
        }),
      },
      ...(options.manySeats
        ? [
            "Priya Natarajan",
            "Samuel Okafor",
            "Lena Fischer",
            "Diego Hernández",
            "Hana Suzuki",
            "Oliver Bennett",
            "Amara Nwosu",
            "Mateo Rossi",
            "Chloe Dubois",
            "Arjun Mehta with a very long display name for a compact window",
            "Sofia Lindqvist",
            "Noah Williams",
            "Yara Haddad",
            "Ethan Clarke",
          ].map((name, index) => ({
            id: `seat-${index + 1}`,
            name,
            email: `seat${index + 1}@example.com`,
            role: index % 4 === 0 ? "admin" : "member",
          }))
        : []),
    ].map((member) => ({
      ...member,
      // The service names each seat's role once the project converts.
      knowledgeRole:
        options.knowledgeRoles === "converted"
          ? member.role === "member"
            ? "consumer"
            : "contributor"
          : null,
    }));
    const user: string = options.role ?? "owner";
    const converted = options.knowledgeRoles === "converted";
    const ownRole = () =>
      members.find((member) => member.id === user)?.knowledgeRole ?? null;
    const off = {
      memory: false,
      session: false,
      plan: false,
      skill: false,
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
            ...(options.knowledgeRoles && {
              knowledgeRoles: converted,
              knowledgeRole: ownRole(),
            }),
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
      syncMinutesMigrated: options.intervalMigrated ?? false,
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
      ...(options.knowledgeRoles && {
        knowledgeRoles: converted,
        knowledgeRole: ownRole(),
      }),
      policy: {
        instructions: { mode: "suggest", create: "suggest", canShare: false },
        memory: { mode: "read", create: "hidden", canShare: false },
      },
      memberRules: [],
      resourceRules: clone(options.resourceRules ?? []),
      resourceCount: 0,
      requests,
    };
    if (options.cachedMembers)
      Object.assign(state, {
        governance: [{ projectId: "one", catalog: { members, access: {} } }],
      });
    let allowMcpRead = true;
    const capture = options.automaticCapture && {
      captureItems: options.automaticCapture.enabled,
      captureNoticeAt: options.automaticCapture.noticed
        ? "2026-12-10T09:00:00Z"
        : null,
      captureKinds: ["session", "skill", "memory"],
    };
    let analyticsOptOut = options.analyticsOptOut ?? false;
    const calls: { command: string; args: any }[] = [];
    const operations = new Map<string, unknown>();
    let failedSharing = false,
      failedBackground = false,
      failedSnapshot = false,
      failedRename = false,
      policyFailed = false,
      operationChecked = false;
    let finishPluginInstall = () => {};
    const pendingPluginInstall = options.pluginUpdates?.deferInstall
      ? new Promise<void>((resolve) => {
          finishPluginInstall = resolve;
        })
      : undefined;
    let finishHostedConnections = () => {};
    const pendingHostedConnections = options.hostedConnections?.defer
      ? new Promise<void>((resolve) => {
          finishHostedConnections = resolve;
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
    let finishCatalog = () => {};
    const pendingCatalog = options.deferCatalog
      ? new Promise<void>((resolve) => {
          finishCatalog = resolve;
        })
      : undefined;
    const controls = {
      codexTrust: options.codexTrust,
      restoreError: options.restoreError ?? "",
      failDeletionCapabilities: options.failDeletionCapabilities ?? false,
      failRefresh: options.failInitial ?? false,
      failService: false,
      failSwitch: false,
      policyFailure: options.policyFailure ?? "",
      convertedElsewhere: false,
      operationChecksOffline: false,
      operationChecksForbidden: false,
      delay: options.delay ?? 0,
      update: options.update ?? { installedVersion: "0.3.0" },
      updateError: options.updateError ?? "",
      updateDelay: options.updateDelay ?? 0,
      pluginCallback: "",
      pluginRequestId: options.pluginRequestId ?? "",
      pluginFirstConnection: options.pluginFirstConnection ?? false,
      pluginReconnectNotice: "",
      pluginSignOutNotice: "",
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
          { host: "opencode", status: "not_installed", installedVersion: null },
          { host: "pi", status: "not_installed", installedVersion: null },
          {
            host: "antigravity",
            status: "not_installed",
            installedVersion: null,
          },
        ],
      },
      pluginUpdateCheckError: options.pluginUpdates?.checkError ?? false,
      pluginUpdateResults: options.pluginUpdates?.results ?? [],
      pluginInstallError: options.pluginUpdates?.installError ?? false,
      pluginRemoveError: options.pluginUpdates?.removeError ?? false,
      pluginDismissError: false,
      hostedConnectionsError: options.hostedConnections?.error ?? "",
      finishHostedConnections: () => finishHostedConnections(),
      finishPluginInstall,
      deferPluginCheck,
      finishPluginCheck: (check: PluginCheck) => {
        finishPluginChecks.get(check)?.();
        finishPluginChecks.delete(check);
        pluginChecks.delete(check);
      },
      finishCatalog,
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
    let signOutChanges = 0;
    // A change that leaves assistants to the person lists them and asks for
    // one notice, as the native side records it.
    const leaveSignOuts = () => {
      if (!options.pluginSignOutsLeft) return;
      controls.pluginUpdateStatus.signOuts = [...options.pluginSignOutsLeft];
      controls.pluginSignOutNotice = `fixture-sign-outs-${++signOutChanges}`;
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
              if (args.reportedNotice === controls.pluginSignOutNotice)
                controls.pluginSignOutNotice = "";
              else controls.pluginReconnectNotice = "";
              return null;
            }
            const signOuts = controls.pluginUpdateStatus.signOuts ?? [];
            if (controls.pluginSignOutNotice && signOuts.length)
              return {
                signOuts: { id: controls.pluginSignOutNotice, hosts: signOuts },
              };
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
                  "orka.feedback",
                  "orka.handoffs.read",
                  "orka.handoffs.create",
                ],
                permissionDescriptions: [
                  "Read local and shared project context.",
                  "Share content, install skills, edit memories and plans, and retry or repair sync.",
                  "Manage project permissions and review requests.",
                  "Open selected sessions in Codex or Claude.",
                  "Read your Only me and team inbox messages. Write access also allows sending and managing messages.",
                  "Report product issues to Thencee administrators when signed in to Thencee Cloud.",
                  "List browser handoffs you own or can access.",
                  "Publish a browser handoff, including links anyone can open.",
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
                  ? "Sign in to Thencee desktop, then reconnect the connector in your assistant."
                  : controls.pluginRequestId
                    ? "Review the request below to allow access."
                    : controls.pluginState === "linked"
                      ? null
                      : controls.pluginState === "idle"
                        ? "No active assistant sessions. Saved access resumes when the assistant connects."
                        : "Reconnect the Thencee connector in your assistant, then approve the new session in Thencee.",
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
              if (typeof failure === "object") {
                return {
                  host: args.host,
                  status: "install_error",
                  installedVersion: null,
                  message: failure.message,
                };
              }
              throw "Plugin installation failed";
            }
            const report = controls.pluginUpdateStatus;
            const installed = {
              host: args.host,
              status: "installed" as const,
              installedVersion: report.bundledVersion,
              kept: options.pluginUpdates?.installKept,
              removable: ["opencode", "pi", "antigravity"].includes(args.host),
            };
            report.hosts = report.hosts.map((entry) =>
              entry.host === args.host
                ? { ...installed, status: "up_to_date" }
                : entry,
            );
            return clone(installed);
          }
          if (command === "dismiss_assistant_sign_out") {
            if (controls.pluginDismissError) {
              controls.pluginDismissError = false;
              throw "Couldn’t save that. Try again.";
            }
            const report = controls.pluginUpdateStatus;
            report.signOuts = report.signOuts?.filter(
              (host) => host !== args.host,
            );
            return null;
          }
          if (command === "remove_orka_plugin") {
            await wait(options.pluginUpdates?.removeDelay ?? 0);
            if (controls.pluginRemoveError) {
              const failure = controls.pluginRemoveError;
              controls.pluginRemoveError = false;
              const left = options.pluginUpdates?.afterRemoveError;
              const report = controls.pluginUpdateStatus;
              if (left) {
                report.hosts = report.hosts.map((entry) =>
                  entry.host === left.host ? left : entry,
                );
              }
              throw typeof failure === "string"
                ? failure
                : new Error("Plugin removal failed");
            }
            const removed = {
              host: args.host,
              status: "not_installed" as const,
              installedVersion: null,
              kept: options.pluginUpdates?.removeKept,
              message: options.pluginUpdates?.removeMessage,
              connectorRemoved: options.pluginUpdates?.removeConnector,
            };
            const report = controls.pluginUpdateStatus;
            report.hosts = report.hosts.map((entry) =>
              entry.host === args.host ? removed : entry,
            );
            return clone(removed);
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
          if (command === "scan_project_folders" && overlapMode)
            return [
              { name: "notes-app", path: coveredPath },
              { name: "docs", path: "/Projects/docs" },
            ];
          if (command === "repository_command" && options.repositoryRecovery) {
            const { action, input } = args;
            if (action === "capabilities")
              return { enabled: true, recovery: true };
            if (action === "jobs") return [];
            if (action === "status") return { connected: true };
            if (action === "access-status") return { state: "ready" };
            if (action === "review-source-folders") {
              if (options.failFolderReviewAfterFirst && folderReviews++ > 0)
                throw new Error("Couldn’t check source folders");
              return input.paths.map((path: string) =>
                overlapMode && path === coveredPath && folderCovered
                  ? { path, state: "blocked", message: coveredMessage }
                  : {
                      path,
                      state: path === "/Projects/desktop" ? "verify" : "new",
                    },
              );
            }
            if (action === "connect-source-folder") {
              if (overlapMode && input.path === coveredPath) {
                folderCovered = true;
                throw new Error(coveredMessage);
              }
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
                  ...(input.allowRemoteMismatch && {
                    remoteMismatch: true,
                    checkoutRemote: "member/fork",
                  }),
                });
              return true;
            }
            if (action === "verify-source-folder") {
              if (options.repositoryRecovery === "remote-mismatch") {
                return {
                  state: "different",
                  checkoutRemote: "member/fork",
                };
              }
              if (options.repositoryRecovery === "owner-verification") {
                return input.path === "/Projects/desktop"
                  ? { state: "needs-owner", checkoutRemote: "example/desktop" }
                  : { state: "verified" };
              }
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
              throw new Error("Couldn’t reach your Thencee service.");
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
              ...(options.hostedConnections && {
                hostedMcp: 1,
                hostedMcpServer: { url: "https://mcp.test.orka/mcp" },
              }),
              ...(options.privateCloudBulk && { privateCloudBulk: 1 }),
              ...((window as any).connectionReverts && {
                connectionReverts: 1,
              }),
              ...(options.accountPreferences && { accountPreferences: 1 }),
            };
          }
          if (command === "settings_command") {
            if (args.action === "hosted-connections") {
              if (
                args.context?.user !== state.user ||
                args.context?.service !== state.config.apiUrl
              )
                throw "Account or service changed. Reopen Settings.";
              await pendingHostedConnections;
              if (controls.hostedConnectionsError) {
                const error = controls.hostedConnectionsError;
                controls.hostedConnectionsError = "";
                throw error;
              }
              const hosted = options.hostedConnections!;
              return {
                hostedMcp: true,
                manageUrl:
                  hosted.manageUrl === undefined
                    ? "https://dashboard.test.orka/connections"
                    : hosted.manageUrl,
                connections: clone(hosted.connections ?? []),
                projectsWithHostedMcpOff: clone(
                  hosted.projectsWithHostedMcpOff ?? [],
                ),
              };
            }
            if (args.action === "connection-revert") {
              if (
                args.context?.user !== state.user ||
                args.context?.service !== state.config.apiUrl
              )
                throw "Account or service changed. Reopen Settings.";
              return (window as any).connectionReverts.handle(args.input);
            }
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
            if (args.action === "analytics-preference")
              return { analyticsOptOut };
            if (args.action === "set-analytics-preference") {
              if (options.failAnalyticsSave)
                throw new Error("Couldn’t save the analytics setting.");
              analyticsOptOut = args.input.analyticsOptOut;
              return { analyticsOptOut };
            }
            if (args.action === "private-cloud-settings")
              return { allowMcpRead };
            if (args.action === "private-capture-settings")
              return capture ?? null;
            if (args.action === "set-private-capture" && capture) {
              if (typeof args.input.captureItems === "boolean")
                capture.captureItems = args.input.captureItems;
              if (args.input.noticeSeen && !capture.captureNoticeAt)
                capture.captureNoticeAt = "2026-12-10T09:00:00Z";
              return { ...capture };
            }
            if (args.action === "set-private-mcp-access") {
              allowMcpRead = args.input.allowMcpRead;
              return { allowMcpRead };
            }
            if (args.action === "save-all-private-cloud")
              return {
                saved: 3,
                skipped: 2,
                failed: 0,
                scanErrors: 0,
                serviceUpdate: options.privateCloudServiceUpdate ?? null,
              };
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
                    ...(options.oneSpace ? { oneSpace: 1 } : {}),
                    ...(options.knowledgeRoles ? { knowledgeRoles: 1 } : {}),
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
            // Another Mac converted the project to knowledge roles.
            if (controls.convertedElsewhere && !catalog.knowledgeRoles) {
              for (const member of catalog.members)
                member.knowledgeRole =
                  member.role === "member" ? "consumer" : "contributor";
              catalog.policyRevision++;
              Object.assign(catalog, {
                knowledgeRoles: true,
                knowledgeRole: ownRole(),
              });
            }
            if (args.action === "catalog") {
              const result = clone(catalog);
              // The catalog lists email invites only.
              result.pendingInvites = result.pendingInvites?.filter(
                (invite) => invite.email,
              );
              // The catalog names an invite's role once the project converts,
              // and an invite without one joins as a consumer.
              if (options.knowledgeRoles)
                result.pendingInvites = result.pendingInvites?.map(
                  (invite) => ({
                    ...invite,
                    knowledgeRole: result.knowledgeRoles
                      ? (invite.knowledgeRole ?? "consumer")
                      : null,
                  }),
                );
              if (args.input.projectId === "two") {
                result.owner = false;
                result.role = "member";
                result.rolePolicies = clone(policies);
                result.rolePolicies.member.memory = "none";
              }
              await wait(controls.delay);
              await pendingCatalog;
              if (controls.failRefresh) throw new Error("Members unavailable");
              return result;
            }
            if (args.action === "role-policy")
              return {
                policies: clone(catalog.rolePolicies),
                policyRevision: catalog.policyRevision,
              };
            if (args.action === "private-saving") {
              if (catalog.role !== "owner" || options.refusePrivateSaving)
                throw new Error(
                  "403: Only the project Owner can change Only me saving",
                );
              return { privateSaving: args.input.enabled };
            }
            if (
              args.action === "policy-operation" &&
              controls.operationChecksOffline
            )
              throw new Error("Service unavailable");
            // The Owner role changed after the review loaded.
            if (
              args.action === "policy-operation" &&
              controls.operationChecksForbidden
            )
              throw new Error("403: Only the Owner can check role changes");
            if (args.action === "policy-operation" && !operationChecked) {
              operationChecked = true;
              if (options.operationCheck === "offline")
                throw new Error("Service unavailable");
              if (options.operationCheck === "not_found")
                return { status: "not_found" };
            }
            if (args.action === "policy-operation")
              return operations.has(args.input.operationId)
                ? {
                    status: "committed",
                    ...(operations.get(args.input.operationId) as object),
                  }
                : { status: "not_found" };
            // A converted project refuses the old role-policy endpoints.
            if (
              catalog.knowledgeRoles &&
              (args.action === "save-role-policy" ||
                args.action === "migration-preview")
            )
              throw new Error(
                "422: This project now uses knowledge roles. Update Orka to change who can publish.",
              );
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
            if (args.action === "knowledge-roles-preview") {
              await wait(controls.delay);
              if (catalog.role !== "owner")
                throw new Error(
                  "403: Only the Owner can review knowledge roles",
                );
              if (catalog.knowledgeRoles)
                throw new Error(
                  "409: This project already uses knowledge roles",
                );
              const reads = { mode: "read", create: "hidden" };
              const publishes = { mode: "publish", create: "publish" };
              const categories = [
                "instructions",
                "memory",
                "skill",
                "plan",
                "session",
              ];
              const seat = (
                member: (typeof members)[number],
                index: number,
              ) => {
                // Jamie suggests and can't see sessions or plans; the admins
                // publish; other members read.
                const reasons = Object.fromEntries(
                  categories.map((category) => [
                    category,
                    member.role === "admin"
                      ? category === "instructions"
                        ? "suggest"
                        : "publish"
                      : member.id === "member"
                        ? category === "instructions"
                          ? "suggest"
                          : category === "plan" || category === "session"
                            ? "hidden"
                            : "read"
                        : index % 3 === 0
                          ? "create"
                          : "read",
                  ]),
                );
                const classified = Object.values(reasons).some(
                  (reason) => reason === "publish" || reason === "create",
                )
                  ? "contributor"
                  : "consumer";
                return {
                  userId: member.id,
                  role: member.role,
                  access: {
                    ...Object.fromEntries(
                      categories.map((category) => [
                        category,
                        reasons[category] === "publish" ? publishes : reads,
                      ]),
                    ),
                    env: member.role === "admin" ? publishes : reads,
                  },
                  reasons,
                  classified,
                  proposed: classified,
                  gainsRead: categories.filter(
                    (category) => reasons[category] === "hidden",
                  ),
                  gainsPublishing: categories.filter(
                    (category) => reasons[category] !== "publish",
                  ),
                  losesSuggest: Object.values(reasons).includes("suggest"),
                  deletesToday:
                    member.role === "admin" || classified === "contributor",
                  losesDelete:
                    member.role === "member" && classified === "contributor",
                  narrowedItems: member.id === "member" ? ["source-one"] : [],
                  previousEnv: member.role === "admin" ? publishes : reads,
                  env: member.role === "admin" ? publishes : reads,
                  envChanged: false,
                  losesEnvRecipients: false,
                };
              };
              return {
                seats: catalog.members
                  .filter((member) => member.role !== "owner")
                  .map(seat),
                pendingInvites: (catalog.pendingInvites ?? []).map(
                  (invite) => ({
                    email: invite.email ?? null,
                    expiresAt: invite.expiresAt,
                    knowledgeRole: invite.knowledgeRole ?? null,
                  }),
                ),
                resourceRules: [
                  {
                    userId: "member",
                    resourceId: "source-one",
                    rule: { mode: "read", create: "hidden" },
                  },
                ],
                accessRequests: [
                  {
                    id: "access-request",
                    projectId: "one",
                    author: "member",
                    type: "access",
                    resourceId: "one",
                    title: "Sessions access request",
                    status: "pending",
                    baseRevision: 0,
                    policyRevision: catalog.policyRevision,
                    previewHash: "access-preview",
                    requestedMode: "read",
                    requestedClass: "session",
                    createdAt: "2026-12-01T12:00:00Z",
                  },
                ],
                conversionHash: catalog.members.length
                  .toString(16)
                  .padStart(2, "0")
                  .repeat(32),
                policyRevision: catalog.policyRevision,
              };
            }
            if (args.action === "knowledge-roles-confirm") {
              await wait(options.saveDelay ?? 0);
              if (controls.policyFailure === "offline")
                throw new Error("Cloud unavailable; local work stays queued");
              if (operations.has(args.input.operationId))
                return operations.get(args.input.operationId);
              if (catalog.knowledgeRoles)
                throw new Error(
                  "409: This project already uses knowledge roles",
                );
              if (controls.policyFailure === "conflict" && !policyFailed) {
                // Someone joins between the preview and the confirmation.
                policyFailed = true;
                catalog.members.push({
                  id: "riley",
                  name: "Riley Park",
                  email: "riley@example.com",
                  role: "member",
                  knowledgeRole: null,
                });
                catalog.policyRevision++;
                throw new Error(
                  "409: Members or permissions changed; review the conversion again",
                );
              }
              if (catalog.role !== "owner")
                throw new Error(
                  "403: Only the Owner can convert to knowledge roles",
                );
              if (args.input.expectedPolicyRevision !== catalog.policyRevision)
                throw new Error(
                  "409: Permissions changed; review the latest values",
                );
              const roles = new Map(
                args.input.roles.map(
                  (role: { userId: string; knowledgeRole: string }) => [
                    role.userId,
                    role.knowledgeRole,
                  ],
                ),
              );
              const seats = catalog.members.filter(
                (member) => member.role !== "owner",
              );
              if (
                roles.size !== seats.length ||
                seats.some((member) => !roles.has(member.id))
              )
                throw new Error(
                  "400: Choose a knowledge role for every current member",
                );
              for (const member of catalog.members)
                member.knowledgeRole =
                  member.role === "owner"
                    ? "contributor"
                    : (roles.get(member.id) as string);
              catalog.policyRevision++;
              Object.assign(catalog, {
                knowledgeRoles: true,
                knowledgeRole: catalog.members.find(
                  (member) => member.id === user,
                )?.knowledgeRole,
              });
              Object.assign(projects[0], {
                knowledgeRoles: true,
                knowledgeRole: catalog.knowledgeRole,
              });
              const conversion = {
                operationId: args.input.operationId,
                knowledgeRoles: true,
                roles: args.input.roles,
                policyRevision: catalog.policyRevision,
              };
              operations.set(args.input.operationId, conversion);
              if (controls.policyFailure === "drop" && !policyFailed) {
                policyFailed = true;
                throw new Error("Cloud unavailable; local work stays queued");
              }
              return conversion;
            }
            if (args.action === "knowledge-role") {
              await wait(options.saveDelay ?? 0);
              if (!catalog.knowledgeRoles)
                throw new Error(
                  "409: Convert this project to knowledge roles first",
                );
              if (catalog.role === "member")
                throw new Error(
                  "403: Only the Owner or an Admin can change knowledge roles",
                );
              if (controls.policyFailure === "offline")
                throw new Error("Service unavailable");
              const target = catalog.members.find(
                (member) => member.id === args.input.userId,
              );
              if (controls.policyFailure === "conflict" && !policyFailed) {
                // Another Admin changed the same seat a moment earlier.
                policyFailed = true;
                if (target) target.knowledgeRole = args.input.knowledgeRole;
                catalog.policyRevision++;
                throw new Error(
                  "409: Membership changed; refresh and review again",
                );
              }
              if (args.input.expectedPolicyRevision !== catalog.policyRevision)
                throw new Error(
                  "409: Membership changed; refresh and review again",
                );
              if (!target) throw new Error("400: Choose a current member");
              if (target.role === "owner")
                throw new Error("400: The Owner is always a contributor");
              if (target.role === "admin" && catalog.role !== "owner")
                throw new Error(
                  "403: Only the Owner can change an Admin's knowledge role",
                );
              if (target.knowledgeRole !== args.input.knowledgeRole) {
                target.knowledgeRole = args.input.knowledgeRole;
                catalog.policyRevision++;
              }
              return {
                userId: target.id,
                knowledgeRole: target.knowledgeRole,
                policyRevision: catalog.policyRevision,
              };
            }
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
          ) {
            if (options.failInviteCapabilities)
              throw new Error("Cloud unavailable; local work stays queued");
            return {
              email: options.emailInvites ?? false,
              ...(options.knowledgeRoles && { knowledgeRoles: true }),
            };
          }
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
                ...(options.knowledgeRoles && {
                  knowledgeRole: args.input.knowledgeRole ?? null,
                }),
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
              ))!;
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
                  "Sync queued changes before deleting this project.",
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
                  "Sync queued changes before leaving this project.",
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
            leaveSignOuts();
          }
          if (command === "sign_out") {
            state.user = "";
            if (!args?.signInAgain) leaveSignOuts();
          }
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
