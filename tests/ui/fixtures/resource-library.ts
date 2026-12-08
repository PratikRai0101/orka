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
}

export type LibraryWindow = Window & { library: LibraryState };

export async function resourceLibraryFixture(
  page: Page,
  options: {
    emptyShared?: boolean;
    emptyLocal?: boolean;
    defer?: boolean;
    team?: boolean;
    restricted?: boolean;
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
    teamCompactSessions?: boolean;
    teamSessionFiles?: boolean;
    compactTeamPreviewDisabled?: boolean;
    browserHandoffSkills?: boolean;
    piSession?: boolean;
    antigravitySession?: boolean;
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
            return {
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
                  role: options.restricted ? "member" : "owner",
                  governed: options.restricted,
                  sharing: {
                    memory: false,
                    session: false,
                    plan: false,
                    skill: false,
                    env: false,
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
              localSkills: options.localSkill ? local("skill") : [],
              governance: [
                {
                  projectId: "project",
                  catalog: {
                    access: options.restricted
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
              sync: { online: false },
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
              auth: { browserOrigin: "https://dashboard.example" },
            };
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
          )
            return { id: "session-local", revision: 1 };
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
