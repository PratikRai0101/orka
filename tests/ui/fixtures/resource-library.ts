import { expect, type Page } from "../support/test.js";
import type {
  ProjectResource,
  SnapshotSource,
} from "../../../apps/mac/src/types.js";

export interface LibraryState {
  user: string;
  apiUrl: string;
  calls: { command: string; args: Record<string, unknown> }[];
  failCatalog: boolean;
  busyCatalog: boolean;
  folderState: "connected" | "reconnect";
  catalogError?: string;
  catalogErrors: string[];
  deferCatalog: boolean;
  finishCatalog?: () => void;
  finishTitle?: (title: string) => void;
  finishCatalogs: (() => void)[];
  tail: number;
  syncMinutes: number;
  /** IDs of items the account saved as Only me. */
  privateItems: string[];
  privateSaving?: boolean;
}

export type LibraryWindow = Window & { library: LibraryState };

export async function resourceLibraryFixture(
  page: Page,
  options: {
    emptyShared?: boolean;
    emptyLocal?: boolean;
    defer?: boolean;
    team?: boolean;
    online?: boolean;
    restricted?: boolean;
    /** The project uses knowledge roles, and this person is a Member with this role. */
    knowledgeRole?: "contributor" | "consumer";
    /** The service's current role when it differs from the one this Mac last saw. */
    catalogKnowledgeRole?: "contributor" | "consumer";
    memoryAccess?: Pick<
      NonNullable<ProjectResource["access"]>,
      "mode" | "create"
    >;
    withoutRepositories?: boolean;
    teammateAvatar?: string;
    teammateSessionTitle?: string;
    cachedLocal?: boolean;
    extraRows?: number;
    boundaryFork?: boolean;
    nativeForkAfterRefresh?: boolean;
    deferredTitleId?: string;
    publicLinks?: boolean;
    browserHandoffs?: boolean;
    privateCloud?: boolean;
    /** False once the project Owner turns off Only me saving. */
    privateSaving?: boolean;
    /** The Owner turned Only me saving off after this Mac last synced. */
    savingTurnedOff?: boolean;
    /** The project shares sessions with the team automatically. */
    automaticSessions?: boolean;
    /** The service predates Only me copies of OpenCode and Antigravity sessions. */
    privateCloudOutdated?: boolean;
    /** The service refuses the save after the preview. */
    privateCloudSaveFails?: boolean;
    teamCompactSessions?: boolean;
    teamSessionFiles?: boolean;
    compactTeamPreviewDisabled?: boolean;
    browserHandoffSkills?: boolean;
    browserHandoffProjects?: boolean;
    piSession?: boolean;
    openCodeSession?: boolean;
    antigravitySession?: boolean;
    /** Adds a teammate's plan from each of Pi, OpenCode and Antigravity. */
    assistantPlans?: boolean;
    localSkill?: boolean;
  } = {},
) {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await page.addInitScript((options) => {
    const library: LibraryState = {
      user: "user",
      apiUrl: "https://library.example",
      calls: [],
      failCatalog: false,
      busyCatalog: false,
      folderState: "connected",
      catalogErrors: [],
      deferCatalog: options.defer ?? false,
      finishCatalogs: [],
      tail: 0,
      syncMinutes: 1,
      privateItems: [],
      privateSaving: options.privateSaving,
    };
    const resource = (
      kind: "memory" | "session" | "plan" | "skill",
      id: string,
      title: string,
      owner: string,
      extra: Partial<Exclude<ProjectResource, { source: SnapshotSource }>> = {},
    ): ProjectResource => ({
      resourceId: `${kind}-${id}`,
      projectId: "project",
      sourceId: "desktop",
      kind,
      source: "codex",
      logicalPath: `codex/${kind}-${id}`,
      title,
      files: [
        {
          path:
            kind === "session"
              ? "session.jsonl"
              : kind === "skill"
                ? "SKILL.md"
                : "content.md",
          hash: `${kind}-${id}`,
          size: 20,
          executable: false,
        },
      ],
      deleted: false,
      hash: `${kind}-${id}`,
      revision: 3,
      owner,
      updatedBy: owner,
      updatedAt: "2026-11-12T10:00:00Z",
      ...extra,
    });
    const shared = options.emptyShared
      ? []
      : (["memory", "session", "plan"] as const).flatMap((kind) => [
          resource(kind, "own", `My shared ${kind}`, "user", {
            updatedBy: "mira",
          }),
          resource(
            kind,
            "teammate",
            (kind === "session" && options.teammateSessionTitle) ||
              `Mira's ${kind}`,
            "mira",
            { updatedBy: "user", source: "claude" },
          ),
          ...(options.antigravitySession && kind === "session"
            ? [
                {
                  ...resource(
                    "session",
                    "agy-shared",
                    "Shared fixture conversation",
                    "mira",
                  ),
                  kind: "session" as const,
                  source: "antigravity" as const,
                },
              ]
            : []),
          ...(options.assistantPlans && kind === "plan"
            ? (
                [
                  ["pi", "Pi release plan", "pi/plans/release.md"],
                  [
                    "opencode",
                    "OpenCode migration plan",
                    "opencode/plans/migration.md",
                  ],
                  [
                    "antigravity",
                    "Antigravity implementation plan",
                    "antigravity/brain/conversation/implementation_plan.md",
                  ],
                ] as const
              ).map(([source, title, logicalPath]) => ({
                ...resource("plan", source, title, "mira"),
                kind: "plan" as const,
                source,
                logicalPath,
              }))
            : []),
          ...Array.from({ length: options.extraRows ?? 0 }, (_, index) =>
            resource(
              kind,
              `extra-${index}`,
              `Archive ${kind} ${index}`,
              "user",
            ),
          ),
          ...(options.boundaryFork && kind === "session"
            ? [
                resource(
                  kind,
                  "boundary-fork",
                  "Archived session fork",
                  "user",
                  {
                    fork: {
                      parentId: "session-extra-37",
                      nativeId: "native-boundary-fork",
                      destination: "desktop",
                      createdAt: "2026-11-12T10:00:00Z",
                    },
                  },
                ),
              ]
            : []),
        ]);
    const local = (kind: ProjectResource["kind"]) =>
      options.emptyLocal
        ? []
        : [
            resource(kind, "local", `Private ${kind} notes`, "user", {
              local: true,
              revision: 0,
              files: [
                {
                  path:
                    kind === "session"
                      ? "session.jsonl"
                      : kind === "skill"
                        ? "SKILL.md"
                        : "content.md",
                  hash: `private-${library.tail}`,
                  size: 20,
                  executable: false,
                },
              ],
            }),
            ...(options.antigravitySession && kind === "session"
              ? [
                  {
                    ...resource(
                      "session",
                      "agy",
                      "Fixture conversation",
                      "user",
                      { local: true, revision: 0 },
                    ),
                    kind: "session" as const,
                    source: "antigravity" as const,
                  },
                ]
              : []),
            ...(options.piSession && kind === "session"
              ? [
                  {
                    ...resource("session", "pi", "Private Pi session", "user", {
                      local: true,
                      revision: 0,
                    }),
                    kind: "session" as const,
                    source: "pi" as const,
                    logicalPath: "pi/fixture",
                  },
                ]
              : []),
            ...(options.openCodeSession && kind === "session"
              ? [
                  {
                    ...resource(
                      "session",
                      "opencode",
                      "Private OpenCode session",
                      "user",
                      { local: true, revision: 0 },
                    ),
                    kind: "session" as const,
                    source: "opencode" as const,
                    logicalPath: "opencode/fixture",
                  },
                ]
              : []),
            resource(kind, "backend", `Backend ${kind} notes`, "user", {
              local: true,
              revision: 0,
              sourceId: "backend",
              source: "claude",
            }),
            ...shared
              .filter((item) => item.kind === kind && item.owner === "user")
              .map((item) => ({
                ...item,
                localChanges: true,
                sharedRevision: item.revision,
                ...(options.nativeForkAfterRefresh &&
                item.resourceId === "session-own"
                  ? { nativeForkParentId: "session-extra-0" }
                  : {}),
              })),
          ];
    // A contributor publishes in every category but ENV; a consumer reads.
    const catalogRole = options.catalogKnowledgeRole ?? options.knowledgeRole;
    const roleAccess = Object.fromEntries(
      ["instructions", "memory", "skill", "plan", "session"].map((category) => [
        category,
        catalogRole === "contributor"
          ? { mode: "publish", create: "publish" }
          : { mode: "read", create: "hidden" },
      ]),
    );
    const rolePolicies = {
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
    Object.assign(window, {
      library,
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        unregisterCallback: () => {},
        invoke: async (command: string, args: Record<string, unknown> = {}) => {
          library.calls.push({ command, args });
          if (command === "governance_command" && args.action === "catalog")
            return options.knowledgeRole
              ? {
                  requests: [],
                  members: [],
                  governed: true,
                  owner: false,
                  role: "member",
                  rolePolicies,
                  knowledgeRoles: true,
                  knowledgeRole: catalogRole,
                  access: roleAccess,
                }
              : {
                  requests: [],
                  members: [],
                  governed: options.restricted ?? false,
                  owner: !options.restricted,
                  role: options.restricted ? "member" : "owner",
                };
          if (command === "snapshot")
            return {
              user: library.user,
              accountProfile: {
                displayName: "Alex",
                avatarData:
                  "data:image/svg+xml,%3Csvg xmlns='http://www.w3.org/2000/svg' width='28' height='28'%3E%3Crect width='28' height='28' fill='%233c4862'/%3E%3Ccircle cx='14' cy='11' r='5' fill='%23c0cadc'/%3E%3Cellipse cx='14' cy='27' rx='10' ry='11' fill='%23c0cadc'/%3E%3C/svg%3E",
              },
              config: {
                apiUrl: library.apiUrl,
                syncMinutes: library.syncMinutes,
              },
              projects: [
                {
                  id: "project",
                  name: "Library",
                  role:
                    options.restricted || options.knowledgeRole
                      ? "member"
                      : "owner",
                  governed:
                    options.restricted || Boolean(options.knowledgeRole),
                  ...(options.knowledgeRole && {
                    rolePolicies,
                    knowledgeRoles: true,
                    knowledgeRole: options.knowledgeRole,
                  }),
                  privateSaving: library.privateSaving,
                  sharing: {
                    memory: false,
                    session: options.automaticSessions ?? false,
                    plan: false,
                    skill: false,
                  },
                  path: options.withoutRepositories
                    ? "/synthetic/library/desktop"
                    : undefined,
                  sources: options.withoutRepositories
                    ? undefined
                    : [
                        {
                          id: "desktop",
                          name: "desktop",
                          path: "/synthetic/library/desktop",
                          folderState: library.folderState,
                        },
                        {
                          id: "backend",
                          name: "backend",
                          path: "/synthetic/library/backend",
                          folderState: "connected",
                        },
                      ],
                },
              ],
              resources: shared,
              privateItems: library.privateItems,
              localSkills: options.localSkill ? local("skill") : [],
              governance: [
                {
                  projectId: "project",
                  catalog: {
                    access: options.knowledgeRole
                      ? roleAccess
                      : options.restricted
                        ? {
                            memory: options.memoryAccess ?? { mode: "hidden" },
                            session: { mode: "hidden" },
                            plan: { mode: "hidden" },
                          }
                        : {},
                    members: [
                      ...(options.team
                        ? [{ id: "user", role: "owner", name: "Alex" }]
                        : []),
                      {
                        id: "mira",
                        role: "member",
                        name: "Mira",
                        avatarUrl: options.teammateAvatar,
                      },
                    ],
                  },
                },
              ],
              bindings: [],
              conflicts: [],
              activity: [],
              outbox: [],
              errors: [],
              sync: { online: options.online ?? false },
              daemon: { running: true },
              devices: [],
              deviceId: "mac",
              background: true,
            };
          if (
            command === "auth_capabilities" &&
            (options.publicLinks ||
              options.browserHandoffs ||
              options.privateCloud ||
              options.teamCompactSessions)
          )
            return {
              ...(options.publicLinks && { artifactLibrary: 1 }),
              ...(options.browserHandoffs && { browserHandoffs: 1 }),
              ...(options.privateCloud && {
                privateCloud: 1,
                cloudSessionPreferences: 1,
              }),
              ...(options.teamCompactSessions && { teamCompactSessions: 1 }),
              ...(options.browserHandoffSkills && { browserHandoffSkills: 1 }),
              ...(options.browserHandoffProjects && {
                browserHandoffProjects: 1,
              }),
              auth: { browserOrigin: "https://dashboard.example" },
            };
          if (
            options.browserHandoffs &&
            command === "handoff_candidates" &&
            args.sessionId === "session-local"
          ) {
            const title = "Private session notes";
            return {
              sessionSnapshot: { snapshotHash: "fixture-handoff", title },
              session: {
                id: args.sessionId,
                title,
                source: "codex",
                messageCount: 5,
                toolCallCount: 1,
              },
              memories: [],
            };
          }
          if (
            command === "settings_command" &&
            args.action === "cloud-session-preferences"
          )
            return { includeToolCalls: false };
          if (
            command === "resource_command" &&
            args.action === "preview-private-cloud"
          ) {
            const input = args.input as Record<string, unknown>;
            if (
              options.privateCloudOutdated &&
              input.resourceId === "session-opencode"
            )
              throw "This Thencee service doesn’t support Only me copies of OpenCode sessions yet. Update the service and try again.";
            return {
              title: "Private session notes",
              snapshotHash: input.includeToolCalls ? "with-tools" : "no-tools",
              expectedRevision: 0,
              saved: false,
              bytes: input.includeToolCalls ? 2400 : 800,
              files: [],
            };
          }
          if (
            command === "resource_command" &&
            args.action === "save-private-cloud"
          ) {
            if (options.savingTurnedOff) {
              library.privateSaving = false;
              throw "The project owner turned off Only me saving for this project";
            }
            if (options.privateCloudSaveFails)
              throw "This item changed. Review the updated copy before saving.";
            const { resourceId } = args.input as { resourceId: string };
            library.privateItems = [...library.privateItems, resourceId];
            return { id: resourceId, revision: 1 };
          }
          if (
            options.teamCompactSessions &&
            command === "resource_command" &&
            args.action === "preview-share"
          ) {
            const input = args.input as Record<string, unknown>;
            if (
              options.compactTeamPreviewDisabled &&
              input.resourceId === "session-pi"
            )
              return {
                title: "Private Pi session",
                previewToken: "full-pi-session",
                piScope: { entries: 24, offBranchEntries: 7 },
                files: [{ path: "session.jsonl", size: 1200 }],
                note: "This snapshot includes all saved branches, including abandoned branches, tool records and reasoning omitted from the reader.",
              };
            return {
              title: "Private session notes",
              previewToken: input.includeToolCalls
                ? "team-with-tools"
                : "team-no-tools",
              compactSession: true,
              files: [
                {
                  path: "transcript.json.gz",
                  size: input.includeToolCalls ? 900 : 300,
                },
              ],
              note: options.teamSessionFiles
                ? "Team members can see this conversation and any project-relative file paths it touched."
                : "Team members can read this compressed conversation and use it to start a continuation.",
            };
          }
          if (command === "sync_progress")
            return { user: library.user, progress: null };
          if (command === "local_resource_catalog") {
            if (args.refresh === false)
              return {
                resources: options.cachedLocal
                  ? local(args.kind as ProjectResource["kind"])
                  : [],
                errors: [],
              };
            if (library.busyCatalog)
              return {
                resources: local(args.kind as ProjectResource["kind"]),
                errors: [],
                refreshPending: true,
              };
            const error = library.failCatalog
              ? new Error(
                  library.catalogError ??
                    "Local folder temporarily unavailable",
                )
              : undefined;
            const result = {
              resources: local(args.kind as ProjectResource["kind"]),
              errors: [...library.catalogErrors],
            };
            if (library.deferCatalog)
              return new Promise((resolve, reject) => {
                library.finishCatalog = () =>
                  error ? reject(error) : resolve(result);
                library.finishCatalogs.push(library.finishCatalog);
              });
            if (error) throw error;
            return result;
          }
          if (command === "session_display_title") {
            if (options.deferredTitleId && args.id === options.deferredTitleId)
              return new Promise<string>((resolve) => {
                library.finishTitle = resolve;
              });
            return null;
          }
          if (command === "session_messages" && args.id === "session-pi")
            return {
              sessionSnapshot: { snapshotHash: "displayed-conversation" },
              messages: [
                {
                  index: 0,
                  role: "assistant",
                  text: "Answer from the saved Pi branch",
                },
              ],
              total: 1,
              offset: 0,
            };
          if (command === "session_messages")
            return {
              sessionSnapshot: { snapshotHash: "displayed-conversation" },
              messages: [
                {
                  index: 0,
                  role: "user",
                  text: `Private session conversation ${library.tail}`,
                },
              ],
              total: 1,
              offset: 0,
            };
          if (command === "inspect_resource")
            return {
              content:
                "# Private project notes\nLocal content remains readable offline.",
              previous: null,
              paths: ["/synthetic/library/content.md"],
            };
          if (command === "session_launch_options")
            return args.id === "session-pi"
              ? [
                  {
                    tool: "pi",
                    destination: "terminal",
                    label: "Terminal",
                    isDefault: true,
                    available: true,
                    mode: "fork",
                  },
                ]
              : { options: [], default: null };
          if (command === "resume_session" && args.id === "session-pi")
            return {
              opened: true,
              instruction: "Session opening requested in Terminal.",
            };
          if (command.startsWith("plugin:")) return null;
          return {};
        },
      },
    });
  }, options);
  await page.goto("/");
  await expect(
    page.getByRole("combobox", { name: "Select project", exact: true }),
  ).toBeVisible();
}
