import type { Page } from "../support/test.js";

interface Call {
  action: string;
  input: Record<string, unknown>;
  context: unknown;
}
export type ConnectionCheck = "capabilities" | "status" | "access-status";
declare global {
  interface Window {
    repositoryCalls: Call[];
    repositoryUsageSignals: string[];
    repositoryControl: {
      access: (value: string) => void;
      fail: (value: boolean) => void;
      complete: (confirmAttachment?: boolean) => void;
      install: () => void;
      revokeClone: () => void;
      finishCheck: (stage: ConnectionCheck) => void;
      holdCheck: (stage: ConnectionCheck) => void;
    };
  }
}
export async function repositoryConnectionsFixture(
  page: Page,
  options: {
    access?: string;
    enabled?: boolean;
    onboarding?: boolean;
    connected?: boolean;
    platform?: "linux" | "windows";
    github?: boolean;
    unbound?: boolean;
    empty?: boolean;
    accounts?: number;
    pagination?: boolean;
    interrupted?: boolean;
    pending?: boolean;
    cloneFailsOnce?: boolean;
    failed?: boolean;
    statusFailsOnce?: boolean;
    multiple?: boolean;
    queued?: boolean;
    reconnect?: boolean;
    repositoryConflict?: boolean;
    delayedAuthStatus?: boolean;
    pollFailsOnce?: boolean;
    pollDeclined?: boolean;
    localMatch?: boolean;
    matchingFailsOnce?: boolean;
    manyRepositories?: number;
    deferConnectionChecks?: boolean;
    reconnectSource?: string;
    firstSync?: boolean;
    folderSelections?: (string | null)[];
    defaultDirectoryUnavailable?: boolean;
  } = {},
) {
  await page.addInitScript((options) => {
    const folderSelections = options.folderSelections ?? ["/chosen/workspace"];
    const repository = {
      id: "4242",
      fullName: "fixtures/private-repo",
      cloneUrl: "https://github.com/fixtures/private-repo.git",
      defaultBranch: "main",
      private: true,
      revision: 1,
    };
    const available = {
      ...repository,
      id: "8484",
      fullName: "fixtures/web-app",
      cloneUrl: "https://github.com/fixtures/web-app.git",
    };
    type Source = {
      id: string;
      name: string;
      repository?: typeof repository;
      repositoryRevision?: number;
      queuedChanges?: number;
      path: string | null;
      folderState: "connected" | "reconnect" | "locate" | "repository-conflict";
      syncStartsAt?: string;
    };
    const source: Source = {
      id: "source",
      name: "private-repo",
      repository: options.unbound ? undefined : repository,
      repositoryRevision: options.unbound ? 0 : 1,
      syncStartsAt: options.firstSync
        ? new Date(Date.now() + 150_000).toISOString()
        : undefined,
      queuedChanges: options.queued ? 1 : undefined,
      path:
        options.connected || options.reconnect || options.repositoryConflict
          ? "/Projects/private-repo"
          : null,
      folderState: options.repositoryConflict
        ? "repository-conflict"
        : options.reconnect
          ? "reconnect"
          : options.connected
            ? "connected"
            : "locate",
    };
    const off = {
      memory: false,
      session: false,
      skill: false,
      plan: false,
    };
    const projects = [
      {
        id: "project",
        name: "Product",
        role: "owner",
        sources: options.empty
          ? []
          : options.multiple
            ? [
                source,
                {
                  ...source,
                  id: "source-two",
                  name: "service",
                  queuedChanges: options.queued ? 0 : undefined,
                  repository: {
                    ...repository,
                    id: "9696",
                    fullName: "fixtures/service",
                  },
                },
              ]
            : [source],
        sharing: off,
      },
    ];
    const jobs: {
      id: string;
      projectId: string;
      sourceId: string;
      state: string;
      message: string;
      destination: string;
      folderIdentity?: string;
    }[] = options.interrupted
      ? [
          {
            id: "job",
            projectId: "project",
            sourceId: "source",
            state: "interrupted",
            message: "Clone complete; connecting was interrupted",
            destination: "/local/Orka/private-repo",
            folderIdentity: "safe-checkout",
          },
        ]
      : [];
    let pollAttempts = 0;
    let matchingAttempts = 0;
    let cloneAttempts = 0,
      statusAttempts = 0,
      accountsInstalled = options.accounts !== 0;
    let access = options.access ?? "ready",
      failure = options.failed ?? false,
      connected = options.github ?? true,
      onboardingActive = options.onboarding ?? false;
    const pendingChecks = new Map<string, Promise<void>>();
    const finishChecks = new Map<string, () => void>();
    const holdCheck = (stage: ConnectionCheck) => {
      pendingChecks.set(
        stage,
        new Promise<void>((resolve) => finishChecks.set(stage, resolve)),
      );
    };
    if (options.deferConnectionChecks) {
      holdCheck("capabilities");
      holdCheck("status");
      holdCheck("access-status");
    }
    const requests = [
      {
        id: "request",
        projectId: "project",
        sourceId: "source",
        requester: options.pending ? "user" : "member",
        githubId: "102",
        githubLogin: "fixture-member",
        repositoryId: "4242",
        fullName: repository.fullName,
        reason: "Need repository access",
        status: "requested",
        revision: 1,
        note: "",
        createdAt: "2026-11-09T08:00:00Z",
        updatedAt: "2026-11-09T08:00:00Z",
        canReview: true,
      },
    ];
    const cloneReceipts = new Map<
      string,
      { onmessage: (value: boolean) => void }
    >();
    Object.assign(window, {
      repositoryCalls: [],
      repositoryUsageSignals: [],
      repositoryControl: {
        holdCheck,
        finishCheck: (stage: ConnectionCheck) => finishChecks.get(stage)?.(),
        revokeClone: () => {
          jobs[0].state = "failed";
          jobs[0].message = "GitHub access revoked";
          access = "access_unavailable";
        },
        install: () => {
          accountsInstalled = true;
        },
        access: (value: string) => {
          access = value;
        },
        fail: (value: boolean) => {
          failure = value;
        },
        complete: (confirmAttachment = false) => {
          for (const job of jobs) {
            job.state = "connected";
            job.message = "Repository connected";
            const item = projects
              .flatMap((project) => project.sources)
              .find((source) => source.id === job.sourceId);
            if (item) {
              item.path = job.destination;
              item.folderState = "connected";
            }
            if (confirmAttachment) cloneReceipts.get(job.id)?.onmessage(true);
          }
        },
      },
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        unregisterCallback: () => {},
        invoke: async (command: string, args: Record<string, unknown> = {}) => {
          if (command === "record_desktop_usage") {
            window.repositoryUsageSignals.push(...(args.events as string[]));
            return;
          }
          if (command === "resource_command") {
            window.repositoryCalls.push({
              action: args.action as string,
              input: args.input as Record<string, unknown>,
              context: null,
            });
            return { paths: [source.path] };
          }
          if (command === "snapshot")
            return structuredClone({
              user: "user",
              platform: options.platform,
              config: { apiUrl: "https://test.orka", syncMinutes: 15 },
              projects,
              resources: [],
              bindings: [],
              conflicts: [],
              activity: [],
              outbox: options.queued
                ? [{ id: "queued", project: "project", error: "Offline" }]
                : [],
              errors: [],
              sync: { online: true },
              daemon: { running: true },
              devices: [],
              deviceId: "mac",
              background: true,
              onboarding: options.onboarding
                ? {
                    active: onboardingActive,
                    location: { ok: true },
                    draft: {
                      step: "discover",
                      projects: [],
                      selected: [],
                      folder: "",
                      sharing: off,
                    },
                  }
                : undefined,
            });
          if (command === "sync_progress")
            return { user: "user", progress: null };
          if (command === "start_source_sync") {
            window.repositoryCalls.push({
              action: command,
              input: args,
              context: null,
            });
            const project = projects.find((project) => project.id === args.id);
            const source = project?.sources.find(
              (source) => source.id === args.sourceId,
            );
            if (source) delete source.syncStartsAt;
            return;
          }
          if (command === "repository_command") {
            const action = args.action as string,
              input = (args.input ?? {}) as Record<string, unknown>;
            window.repositoryCalls.push({
              action,
              input,
              context: args.context,
            });
            const pendingCheck = pendingChecks.get(action);
            if (pendingCheck) await pendingCheck;
            if (action === "capabilities")
              return {
                enabled: options.enabled ?? true,
                recovery: options.repositoryConflict === true,
              };
            if (action === "status") {
              if (options.statusFailsOnce && statusAttempts++ === 0)
                throw new Error("GitHub status unavailable");
              if (options.delayedAuthStatus && connected)
                await new Promise((resolve) => setTimeout(resolve, 120));
              return {
                connected,
                identity: connected
                  ? { id: "101", login: "fixture-owner" }
                  : null,
                installationUrl:
                  "https://github.com/apps/orka/installations/new",
              };
            }
            if (action === "access-status") {
              if (failure) throw new Error("Service unavailable");
              return {
                state: !connected
                  ? "not_connected"
                  : input.sourceId === options.reconnectSource
                    ? "reconnect"
                    : access,
                checkedAt: "2026-11-09T08:00:00Z",
              };
            }
            if (action === "begin")
              return {
                id: "authorization",
                userCode: "ABCD-EFGH",
                verificationUrl: "https://github.com/login/device",
                interval: 5,
                expiresIn: 900,
              };
            if (action === "poll") {
              if (options.pollFailsOnce && pollAttempts++ === 0)
                throw new Error("Temporary network failure");
              if (options.pollDeclined) return { error: "access_denied" };
              connected = true;
              return { connected: true };
            }
            if (action === "disconnect") {
              connected = false;
              return { ok: true };
            }
            if (action === "matching-source") {
              if (options.matchingFailsOnce && matchingAttempts++ === 0)
                throw new Error(
                  "More than one connected folder matches this repository",
                );
              return options.localMatch ? { sourceId: "source" } : null;
            }
            if (action === "jobs") return structuredClone(jobs);
            if (action === "default-directory") {
              if (options.defaultDirectoryUnavailable)
                throw new Error("Cannot locate your home folder");
              return "/local/Orka";
            }
            if (action === "installations")
              return {
                items: !accountsInstalled
                  ? []
                  : options.accounts === 2
                    ? [
                        { id: "17", name: "fixtures" },
                        { id: "18", name: "team" },
                      ]
                    : [{ id: "17", name: "fixtures" }],
                nextPage: null,
              };
            if (action === "repositories")
              return {
                items: [
                  ...(options.repositoryConflict ? [repository] : []),
                  input.installationId === "18"
                    ? { ...available, fullName: "team/web-app" }
                    : available,
                  ...(options.matchingFailsOnce
                    ? [
                        {
                          ...available,
                          id: "9999",
                          fullName: "fixtures/another-app",
                        },
                      ]
                    : []),
                  ...Array.from(
                    { length: options.manyRepositories ?? 0 },
                    (_, index) => ({
                      ...available,
                      id: `many-${index}`,
                      fullName: `fixtures/repo-${index}`,
                    }),
                  ),
                ],
                nextPage: options.pagination && input.page === 1 ? 2 : null,
              };
            if (action === "add-source") {
              const project = projects.find(
                (project) => project.id === input.projectId,
              )!;
              project.sources.push({
                id: "added",
                name: "web-app",
                repository: available,
                repositoryRevision: 1,
                path: null,
                folderState: "locate",
              });
              return { sourceId: "added", repository: available, revision: 1 };
            }
            if (action === "bind") {
              const item = projects
                .flatMap((project) => project.sources)
                .find((source) => source.id === input.sourceId)!;
              item.repository = available;
              item.repositoryRevision = 1;
              return { ok: true };
            }
            if (action === "unlink") {
              delete source.repository;
              source.repositoryRevision = 2;
              return { ok: true };
            }
            if (action === "clone") {
              if (options.cloneFailsOnce && cloneAttempts++ === 0)
                throw new Error("Destination already exists");
              const job = {
                id: "job",
                projectId: String(input.projectId),
                sourceId: String(input.sourceId),
                state: "cloning",
                message: "Git transfer: 45%",
                destination: `${input.directory}/${input.folderName}`,
              };
              jobs.unshift(job);
              if (args.onCloneConnected)
                cloneReceipts.set(
                  job.id,
                  args.onCloneConnected as {
                    onmessage: (value: boolean) => void;
                  },
                );
              return structuredClone(job);
            }
            if (action === "cancel-clone") {
              jobs[0].state = "canceled";
              jobs[0].message = "Clone canceled";
              return { ok: true };
            }
            if (action === "retry-connect") {
              window.repositoryControl.complete();
              return { ok: true };
            }
            if (action === "request-access") {
              requests[0].requester = "user";
              return { id: "request" };
            }
            if (action === "requests")
              return { items: requests, nextOffset: null };
            if (action === "review") {
              requests[0].status = String(input.status);
              requests[0].revision++;
              return { ok: true };
            }
            return {};
          }
          if (command === "cloud_action") {
            if (args.action === "join") {
              projects[0].role = "member";
              return { id: "project", repositorySetup: true };
            }
            projects.push({
              id: "created",
              name: String((args.input as { name: string }).name ?? "Joined"),
              role: "owner",
              sources: [],
              sharing: off,
            });
            return { id: "created", repositorySetup: true };
          }
          if (command === "plugin:dialog|open") {
            window.repositoryCalls.push({
              action: command,
              input: args,
              context: null,
            });
            return folderSelections.shift() ?? null;
          }
          if (command === "connect_project_sources") {
            source.path = "/chosen/workspace";
            source.folderState = "connected";
            return {};
          }
          if (command === "disconnect_project_source") {
            const item = projects
              .find((project) => project.id === args.id)
              ?.sources.find((source) => source.id === args.sourceId);
            if (item) {
              item.path = null;
              item.folderState = "locate";
            }
            return {};
          }
          if (command === "project_skill_usage") return { counts: {} };
          if (command === "auth_capabilities")
            return {
              auth: { password: true },
              repositories: { github: options.enabled === false ? 0 : 1 },
            };
          if (command === "governance_command")
            return {
              governed: false,
              owner: true,
              policyRevision: 1,
              policy: {},
              access: {},
              members: [{ id: "user", name: "Fixture", role: "owner" }],
              memberRules: [],
              resourceCount: 0,
              requests: [],
            };
          if (command === "onboarding_command") {
            if (args.action === "complete") onboardingActive = false;
            return {
              displayName: "Fixture",
              jobRole: "Engineer",
              supported: true,
            };
          }
          return {};
        },
      },
    });
  }, options);
  await page.goto("/");
  if (options.onboarding) return;
  await page.getByRole("button", { name: "Settings", exact: true }).click();
  await page
    .getByRole("region", { name: "Settings", exact: true })
    .getByRole("button", { name: "General", exact: true })
    .click();
}
