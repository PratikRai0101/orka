import { test, expect, type Page } from "./support/test.js";
import { AxeBuilder } from "@axe-core/playwright";

type Options = {
  browserHandoffs?: "conflict" | "live";
  oversizedSessions?: boolean;
  oversizedReaderIssue?:
    "oversized_transcript_compressed" | "oversized_transcript_inherited";
  holdIncomingConversation?: boolean;
  forks?: number;
  appIcons?: Record<string, string | null>;
  launchOptions?: "missing-default" | "slow" | "error";
  disconnected?: boolean;
  cliOrigin?: boolean;
  noApps?: boolean;
  deletedCandidate?: boolean;
  promptError?: boolean;
  savePath?: string | null;
  resumeError?: boolean;
  offline?: boolean;
  exportError?: boolean;
  manualResume?: boolean;
  sessionTitle?: string;
  sessionLineageFirst?: boolean;
  sessionLinkError?: boolean;
  terminalSaveError?: boolean;
  savedTerminal?: "warp" | "iterm2";
  sessionMessages?: [string, string];
  deepLink?: string;
  slowSnapshot?: boolean;
  skillContent?: string;
  skillFailure?: "error" | "null content";
  memberCatalog?: "cached" | "fetch" | "unavailable";
  slowMemberCatalog?: boolean;
  knowledgeRole?: "consumer";
  changeEvidence?: boolean;
};

async function detailFixture(page: Page, options: Options = {}) {
  await page.addInitScript((options: Options) => {
    const user = options.memberCatalog
      ? "11111111-1111-4111-8111-111111111111"
      : "user";
    const teammate = options.memberCatalog
      ? "22222222-2222-4222-8222-222222222222"
      : "mira";
    const members = [
      { id: user, role: "owner", name: "Saket Rao" },
      { id: teammate, role: "member", name: "Mira Shah" },
    ];
    const resources = [
      {
        resourceId: "memory-a",
        projectId: "one",
        kind: "memory",
        title: "Design decisions",
      },
      {
        resourceId: "plan-codex",
        projectId: "one",
        kind: "plan",
        title: "Codex implementation plan",
        source: "codex",
      },
      {
        resourceId: "plan-claude",
        projectId: "one",
        kind: "plan",
        title: "Claude release plan",
        source: "claude",
      },
      {
        resourceId: "memory-b",
        projectId: "one",
        kind: "memory",
        title: "Architecture notes",
        source: "claude",
        owner: "mira",
        updatedBy: "mira",
        updatedAt: "2026-10-01T09:00:00Z",
      },
      {
        resourceId: "skill-e",
        projectId: "one",
        kind: "skill",
        title: "Review checklist",
        files: ["SKILL.md", "references/tokens.md"],
      },
      {
        resourceId: "session-c",
        projectId: "one",
        kind: "session",
        title: "Imported session",
        files: options.sessionLineageFirst
          ? [
              "lineage/00000000-0000-4000-8000-000000000001/1.jsonl",
              "session.jsonl",
            ]
          : undefined,
      },
      {
        resourceId: "session-m",
        projectId: "one",
        kind: "session",
        title: "Imported session",
        source: "claude",
        owner: "mira",
        updatedBy: "mira",
        updatedAt: "2026-10-02T09:00:00Z",
      },
      {
        resourceId: "skill-b",
        projectId: "two",
        kind: "skill",
        title: "Writing guide",
      },
    ].map((r) => ({
      fork: undefined as
        | {
            parentId: string;
            nativeId: string;
            destination: string;
            createdAt: string;
          }
        | undefined,
      localForkId: undefined as string | undefined,
      source: "codex",
      updatedAt: "2026-10-04T10:00:00Z",
      deleted: false,
      revision: 1,
      ...r,
      owner: r.owner === "mira" ? teammate : user,
      updatedBy: r.updatedBy === "mira" ? teammate : user,
      logicalPath: `codex/${r.resourceId}`,
      files: (
        (r as { files?: string[] }).files ?? [
          r.kind === "skill"
            ? "SKILL.md"
            : r.kind === "session"
              ? "session.jsonl"
              : "content.md",
        ]
      ).map((path) => ({ path, hash: "hash", size: 10 })),
    }));
    const oversizedCatalog = options.oversizedSessions
      ? [
          {
            ...resources.find(
              (resource) => resource.resourceId === "session-c",
            )!,
            title: "Long maintenance session",
            localChanges: true,
            sharedRevision: 1,
            oversizedLocalSession: { sizeBytes: 151_000_000 },
            files: [],
          },
          {
            ...resources.find(
              (resource) => resource.resourceId === "session-c",
            )!,
            resourceId: "session-oversized",
            logicalPath: "codex/session-oversized",
            title: "Local release investigation",
            revision: 0,
            local: true,
            oversizedLocalSession: { sizeBytes: 172_000_000 },
            files: [],
          },
        ]
      : [];
    const titles: Record<string, string> = {
      "session-c": options.sessionTitle ?? "Polish navigation",
      "session-m": "Shared planning",
    };
    const addFork = (parentId: string) => {
      const parent = resources.find((r) => r.resourceId === parentId)!;
      const id = `fork-${resources.filter((r) => r.fork).length + 1}`;
      const child = {
        ...parent,
        resourceId: id,
        revision: 0,
        localForkId: undefined,
        fork: {
          parentId,
          nativeId: `native-${id}`,
          destination: "desktop",
          createdAt: "2026-11-02T00:00:00Z",
        },
      };
      titles[id] = `Fork ${resources.filter((r) => r.fork).length + 1}`;
      resources.push(child);
      parent.localForkId = id;
      return child;
    };
    for (let n = 0; n < (options.forks ?? 0); n++) addFork("session-c");
    if ((options.forks ?? 0) > 1) addFork("fork-1");
    const calls: { name: string; args?: Record<string, unknown> }[] = [];
    let snapshots = 0;
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          (window as any).copiedText = text;
        },
      },
    });
    Object.assign(window, {
      invokeCalls: calls,
      failedSkillReads: 0,
      isTauri: true,
      __TAURI_INTERNALS__: {
        transformCallback: (callback: unknown) => {
          (window as any).reviewDeepLink = callback;
          return 1;
        },
        unregisterCallback: () => {},
        invoke: async (name: string, args?: Record<string, unknown>) => {
          calls.push({ name, args });
          if (options.browserHandoffs && name === "auth_capabilities")
            return {
              browserHandoffs: 1,
              auth: { browserOrigin: "https://dashboard.example" },
            };
          if (
            name === "handoff_candidates" &&
            (args?.sessionSnapshot as { localContentRevision?: string })
              ?.localContentRevision
          ) {
            const { localContentRevision } = args!.sessionSnapshot as {
              localContentRevision: string;
            };
            const session = oversizedCatalog.find(
              (item) => item.resourceId === args?.sessionId,
            )!;
            return {
              session: {
                id: session.resourceId,
                title: session.title,
                source: session.source,
                messageCount: 2,
                toolCallCount: 0,
              },
              sessionSnapshot: {
                localContentRevision,
                conversationHash: `dialogue-${session.resourceId}`,
                title: session.title,
              },
              memories: [],
            };
          }
          if (
            name === "handoff_candidates" &&
            options.browserHandoffs === "live" &&
            args?.sessionSnapshot
          )
            throw new Error(
              "The session or a selected memory changed. Reopen the handoff to review it again.",
            );
          if (name === "handoff_candidates")
            return {
              session: {
                id: "session-c",
                title: "Incoming session",
                source: "codex",
                messageCount: 1,
                toolCallCount: 0,
              },
              sessionSnapshot: {
                conflictId: "conflict-1",
                snapshotHash: "incoming-content",
                title: "Incoming session",
              },
              memories: [],
            };
          if (name === "create_handoff")
            throw new Error("Test stopped after recording the request.");
          if (name === "local_resource_catalog" && options.oversizedSessions) {
            return {
              resources:
                args?.kind === "session" && args.projectId === "one"
                  ? oversizedCatalog
                  : [],
              errors: [],
            };
          }
          if (name === "snapshot") {
            if (options.slowSnapshot && snapshots++ === 0)
              await new Promise((resolve) => setTimeout(resolve, 300));
            return {
              user,
              governance:
                options.memberCatalog === "cached"
                  ? [{ projectId: "one", catalog: { access: {}, members } }]
                  : [],
              config: { apiUrl: "https://test.local", syncMinutes: 15 },
              projects: [
                {
                  id: "one",
                  name: "Orka",
                  path: options.disconnected ? null : "/test/orka",
                  // The project's Owner always contributes.
                  role: options.knowledgeRole ? "member" : "owner",
                  knowledgeRole: options.knowledgeRole,
                },
                {
                  id: "two",
                  name: "Studio",
                  path: "/test/studio",
                  role: "owner",
                },
              ],
              resources: resources.map((resource) => ({ ...resource })),
              bindings: options.changeEvidence
                ? [
                    {
                      projectId: "one",
                      resourceId: "skill-e",
                      installationState: "retained",
                      availableRevision: 1,
                      heldSkillEvidence: {
                        score: 1,
                        reason: "unverified_combination",
                      },
                    },
                  ]
                : [],
              reviewRequests: options.changeEvidence
                ? [
                    {
                      id: "held-memory",
                      projectId: "one",
                      resourceId: "memory-a",
                      author: user,
                      decisionKind: "memory_conflict",
                      retained: true,
                      evidenceScore: 0,
                      evidenceReason: "no_verified_evidence",
                    },
                    {
                      id: "other-member-hold",
                      projectId: "one",
                      resourceId: "memory-a",
                      author: teammate,
                      decisionKind: "memory_conflict",
                      retained: true,
                      evidenceScore: 1,
                      evidenceReason: "corroborating_citation",
                    },
                  ]
                : [],
              conflicts:
                options.browserHandoffs === "live"
                  ? []
                  : [
                      {
                        id: "conflict-1",
                        resourceId: "session-c",
                        author: teammate,
                        deviceId: "other-device",
                        candidate: {
                          ...resources.find(
                            (r) => r.resourceId === "session-c",
                          ),
                          deleted: Boolean(options.deletedCandidate),
                        },
                        revision: 1,
                      },
                    ],
              activity: options.memberCatalog
                ? [
                    {
                      id: "copy-notice",
                      resourceId: "session-c",
                      copyId: "session-m",
                      author: teammate,
                      notifyOwner: user,
                    },
                  ]
                : [],
              outbox: [],
              errors: [],
              sync: options.offline
                ? { online: false, error: "Service unavailable" }
                : { online: true },
              daemon: { running: true },
              devices: [],
              deviceId: "device",
              background: true,
            };
          }
          if (name === "governance_command" && args?.action === "catalog") {
            if (!options.memberCatalog) return {};
            if (options.memberCatalog === "unavailable")
              throw new Error("Offline");
            const projectId = (args.input as { projectId: string }).projectId;
            if (options.slowMemberCatalog && projectId === "one")
              await new Promise<void>((resolve) => {
                (window as any).finishMemberCatalog = resolve;
              });
            return {
              requests: [],
              members:
                projectId === "one"
                  ? members
                  : [{ id: user, role: "owner", name: "Studio account" }],
            };
          }
          if (name === "plugin:deep-link|get_current")
            return options.deepLink ? [options.deepLink] : null;
          if (name === "session_launch_options") {
            if (
              options.launchOptions === "error" &&
              !(window as any).launchRecovered
            )
              throw new Error("App discovery unavailable");
            if (
              options.launchOptions === "slow" ||
              (window as any).deferLaunchRecovery
            )
              await new Promise<void>((resolve) => {
                (window as any).finishLaunchOptions = resolve;
              });
            const source =
              resources.find((r) => r.resourceId === args?.id)?.source ??
              "codex";
            const selected = resources.find((r) => r.resourceId === args?.id);
            if (options.noApps) return [];
            const tools = [source, source === "codex" ? "claude" : "codex"];
            // The native layer lists a saved terminal first.
            const terminals = ["terminal", "warp", "iterm2"].sort(
              (a, b) =>
                Number(b === options.savedTerminal) -
                Number(a === options.savedTerminal),
            );
            const destinations = options.cliOrigin
              ? [...terminals, "desktop"]
              : ["desktop", ...terminals];
            const result = tools.flatMap((tool) =>
              destinations.map((destination) => ({
                tool,
                destination,
                label:
                  destination === "desktop"
                    ? tool === "claude"
                      ? "Claude Desktop"
                      : "Codex"
                    : destination === "terminal"
                      ? "Terminal"
                      : destination === "warp"
                        ? "Warp"
                        : "iTerm2",
                icon:
                  options.appIcons?.[
                    destination === "desktop" ? tool : destination
                  ] ?? null,
                available:
                  !options.disconnected &&
                  !(
                    options.launchOptions === "missing-default" &&
                    tool === source &&
                    destination === "desktop"
                  ),
                reason: options.disconnected
                  ? "Connect this session's repository on this Mac"
                  : options.launchOptions === "missing-default" &&
                      tool === source &&
                      destination === "desktop"
                    ? "Update the desktop resume integration"
                    : null,
                isDefault: false,
                mode:
                  tool === source
                    ? selected?.fork || selected?.localForkId
                      ? "resume"
                      : "fork"
                    : "handoff",
                forkAvailable: !options.disconnected,
              })),
            );
            const primary = result.find((option) => option.available);
            if (primary) primary.isDefault = true;
            return result;
          }
          if (name === "session_handoff_prompt") {
            if (options.promptError) throw new Error("Missing session history");
            return {
              text: "Continue the task from this conversation.\n\n## You\n\nOriginal request\n\n## Assistant\n\nComplete answer",
              revision: 1,
            };
          }
          if (name === "resume_session") {
            if (options.manualResume && args?.destination === "warp")
              return {
                opened: false,
                manualCommand:
                  "cd -- '/test/orka' && /usr/bin/env CODEX_HOME='/test/codex' '/test/bin/codex' resume 'exact-native-id'",
              };
            if (options.resumeError)
              throw new Error("Could not launch destination");
            const resource = resources.find((r) => r.resourceId === args?.id);
            if (
              options.forks !== undefined &&
              resource &&
              args?.tool === resource.source
            ) {
              const child =
                args?.fork || (!resource.fork && !resource.localForkId)
                  ? addFork(resource.resourceId)
                  : resource.fork
                    ? resource
                    : resources.find(
                        (r) => r.resourceId === resource.localForkId,
                      )!;
              return {
                opened: true,
                nativeId: child.fork?.nativeId,
                resourceId: child.resourceId,
                instruction: "Session opening requested.",
              };
            }
            return {
              opened: true,
              instruction:
                args?.tool !== resource?.source
                  ? `Opened ${args?.tool === "claude" ? "Claude" : "Codex"}'s new-session composer.`
                  : resource?.owner !== user
                    ? "Opened native session. Your continuation will be saved as a copy."
                    : "Opened native session.",
            };
          }
          if (name === "plugin:dialog|save") return options.savePath ?? null;
          if (name === "export_bundle" && options.exportError)
            throw new Error("Destination is not writable");
          if (name === "session_display_title")
            return titles[String(args?.id)] ?? null;
          if (name === "session_messages") {
            if (options.holdIncomingConversation && args?.conflictId)
              await new Promise<void>((resolve) => {
                (
                  window as unknown as { finishIncomingRead: () => void }
                ).finishIncomingRead = resolve;
              });
            return {
              sessionSnapshot: args?.conflictId
                ? {
                    conflictId: args.conflictId,
                    snapshotHash: "incoming-content",
                  }
                : { snapshotHash: "conversation-version" },
              messages: [
                {
                  index: 0,
                  role: "user",
                  text:
                    options.sessionMessages?.[0] ??
                    (args?.conflictId
                      ? "Incoming conversation"
                      : "Session conversation"),
                },
                {
                  index: 1,
                  role: "assistant",
                  text: options.sessionMessages?.[1] ?? "Done.",
                },
              ],
              total: 2,
              offset: 0,
            };
          }
          if (
            name === "open_transcript" &&
            args?.localOriginal === true &&
            !args.conflictId &&
            oversizedCatalog.some(
              (resource) => resource.resourceId === args?.id,
            )
          ) {
            if (options.oversizedReaderIssue)
              throw options.oversizedReaderIssue;
            return {
              readerId: `oversized-transcript-${String(args?.id)}`,
              sessionSnapshot: null,
              localContentRevision: `original-${String(args?.id)}`,
            };
          }
          if (name === "open_transcript")
            return {
              readerId:
                "fixture-transcript-" + String(args?.conflictId ?? "current"),
              sessionSnapshot: {
                ...(args?.conflictId ? { conflictId: args.conflictId } : {}),
                snapshotHash: args?.conflictId
                  ? "incoming-snapshot"
                  : "shared-snapshot",
              },
            };
          if (
            name === "read_transcript" &&
            String(args?.readerId).startsWith("oversized-transcript-")
          ) {
            const text =
              "## User\n\nFirst turn from the original file on this Mac.\n\n" +
              "## Assistant\n\n" +
              "The native transcript reader loads bounded pages.\n".repeat(
                960,
              ) +
              "Final turn from the original file.\n";
            const max = Number(args?.maxBytes);
            const offset = args?.before
              ? Math.max(0, Number(args.offset) - max)
              : typeof args?.offset === "number"
                ? args.offset
                : text.length - max;
            const nextOffset = args?.before
              ? Number(args.offset)
              : Math.min(text.length, offset + max);
            return {
              offset,
              nextOffset,
              text: text.slice(offset, nextOffset),
              eof: nextOffset === text.length,
            };
          }
          if (
            name === "read_transcript" &&
            options.oversizedSessions &&
            args?.readerId === "fixture-transcript-current"
          ) {
            const text =
              "## User\n\nLast published version of this conversation.\n";
            return { offset: 0, text, nextOffset: text.length, eof: true };
          }
          if (name === "read_transcript") {
            const text = "# Preview\nSome content";
            return { offset: 0, text, nextOffset: text.length, eof: true };
          }
          if (name === "close_transcript") return null;
          if (name === "open_web_link" && options.sessionLinkError)
            throw new Error("Cannot open your browser");
          if (name === "set_session_terminal" && options.terminalSaveError)
            throw new Error("Couldn’t save the terminal choice");
          if (
            name === "inspect_resource" &&
            args?.file === "SKILL.md" &&
            options.skillFailure
          ) {
            (window as any).failedSkillReads += 1;
            if (options.skillFailure === "error")
              throw new Error("skill unavailable");
            return { content: null, previous: null, paths: [] };
          }
          if (name === "inspect_resource")
            return {
              content: String(args?.id).startsWith("plan-")
                ? "# Plan steps\n\n- [x] Design\n- [ ] Implement\n\nVerify the release."
                : args?.file === "SKILL.md"
                  ? (options.skillContent ??
                    "---\nname: Review checklist\ndescription: How we review.\n---\n# Preview\nSome content")
                  : "# Preview\nSome content",
              previous: "Old content",
              conversation: "Session conversation",
              paths: ["SKILL.md"],
            };
          if (name.startsWith("plugin:")) return null;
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

const heading = (page: Page) => page.locator(".workspace-header h1");

for (const [action, row, title] of [
  ["Resolve", "Imported session", "Polish navigation"],
])
  test(`header ${action} guards Settings drafts and opens the session`, async ({
    page,
  }) => {
    await detailFixture(page, { memberCatalog: "cached" });
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    const settings = page.getByRole("region", {
      name: "Settings",
      exact: true,
    });
    await settings
      .getByRole("button", { name: "General", exact: true })
      .click();
    const name = settings.getByRole("textbox", {
      name: "Project name",
      exact: true,
    });
    await name.fill("Unsaved project name");
    const openSession = async () => {
      await page.locator(".workspace-header .sync-status").click();
      await page
        .getByRole("dialog", { name: "Sync status and notifications" })
        .getByRole("button", { name: `${action} ${row}`, exact: true })
        .click();
    };
    const dialog = page.getByRole("dialog", {
      name: "Save your changes?",
      exact: true,
    });
    await openSession();
    await expect(dialog).toBeVisible();
    await dialog.getByRole("button", { name: "Stay", exact: true }).click();
    await expect(name).toHaveValue("Unsaved project name");
    await openSession();
    await dialog.getByRole("button", { name: "Discard", exact: true }).click();
    await expect(settings).toHaveCount(0);
    await expect(
      page
        .locator(".session-view")
        .getByRole("heading", { name: title, exact: true }),
    ).toBeVisible();
  });

test("resource skeletons keep the reader header and navigation usable", async ({
  page,
}) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      if (name === "inspect_resource" && args.id === "memory-a")
        await new Promise<void>((resolve) => {
          w.finishContentLoad = resolve;
        });
      return original(name, args);
    };
  });
  await page
    .getByRole("region", { name: "Recent Updates" })
    .getByRole("button", { name: /^Design decisions/ })
    .click();
  const view = page.getByRole("region", { name: "Memory details" });
  const title = view.getByRole("heading", {
    name: "Design decisions",
    exact: true,
  });
  await expect(title).toBeVisible();
  await page.evaluate(() => document.fonts.ready);
  const before = await title.boundingBox();
  await expect(view.locator(".loading-region")).toHaveAttribute(
    "aria-busy",
    "true",
  );
  await expect(
    view.getByRole("heading", { name: "Project notes", exact: true }),
  ).toHaveCount(0);
  await page.evaluate(() => {
    for (const sheet of Array.from(document.styleSheets)) {
      for (let i = sheet.cssRules.length - 1; i >= 0; i--) {
        if (sheet.cssRules[i].cssText.startsWith("@scope")) sheet.deleteRule(i);
      }
    }
  });
  const sample = view.locator("[skullet-ghost] h1");
  await expect(sample).toHaveCSS("visibility", "hidden");
  expect((await sample.boundingBox())!.height).toBeGreaterThan(0);
  await expect(
    view.locator("[skullet-layer] [skullet-rect]").first(),
  ).toBeVisible();
  await expect(view.locator("[skullet-layer]")).toHaveCSS(
    "mask-image",
    "linear-gradient(rgb(0, 0, 0) 35%, rgba(0, 0, 0, 0))",
  );
  await expect(
    page.getByRole("button", { name: "Back to Memories", exact: true }),
  ).toBeEnabled();
  await page.screenshot({ path: "artifacts/resource-loading.png" });
  await page.evaluate(() => (window as any).finishContentLoad());
  await expect(
    view.getByRole("heading", { name: "Preview", exact: true }),
  ).toBeVisible();
  await expect(view.locator(".loading-region")).not.toHaveAttribute(
    "aria-busy",
    "true",
  );
  await expect(
    view.getByRole("article", { name: "Rendered Markdown" }),
  ).toHaveCSS("mask-image", "none");
  expect(await title.boundingBox()).toEqual(before);
});

test("skeleton shapes never persist resource URLs or paths", async ({
  page,
}) => {
  await page.clock.install();
  await page.addInitScript(() => {
    localStorage.setItem("skullet:shapes", "old private layout");
    const writes: string[] = [];
    const original = Storage.prototype.setItem;
    Storage.prototype.setItem = function (key, value) {
      if (key === "skullet:shapes") writes.push(value);
      original.call(this, key, value);
    };
    Object.assign(window, { skeletonWrites: writes });
  });
  await detailFixture(page, {
    skillContent:
      "# Private resource\n\n[Internal document](https://private.example/design?access_token=test-secret)\n\n[Source](internal/private-project.md)",
  });
  await page.getByRole("button", { name: /^Skills/ }).click();
  await page
    .locator(".index-table tbody tr")
    .filter({ hasText: "Review checklist" })
    .click();
  await expect(
    page
      .getByRole("article", { name: "Rendered Markdown" })
      .getByRole("link", { name: "Internal document" }),
  ).toBeVisible();
  await page.clock.runFor(1000);
  expect(
    await page.evaluate(() => localStorage.getItem("skullet:shapes")),
  ).toBe(null);
  expect(await page.evaluate(() => (window as any).skeletonWrites)).toEqual([]);
});

test("conversation skeletons give way to virtualized turns and paging preserves existing messages", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      if (name !== "session_messages") return original(name, args);
      await new Promise<void>((resolve) => {
        w.finishMessageLoad = resolve;
      });
      return {
        messages: Array.from({ length: 40 }, (_, index) => ({
          index: index + args.offset,
          role: index % 2 ? "assistant" : "user",
          text: `Message ${index + args.offset}`,
        })),
        offset: args.offset,
        total: 80,
      };
    };
  });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  const view = page.getByRole("region", { name: "Session details" });
  await expect(view.locator(".loading-region")).toHaveAttribute(
    "aria-busy",
    "true",
  );
  await expect(view.getByRole("article")).toHaveCount(0);
  await expect(view.locator("[skullet-layer]")).toHaveCSS(
    "mask-image",
    "linear-gradient(rgb(0, 0, 0) 35%, rgba(0, 0, 0, 0))",
  );
  await page.screenshot({ path: "artifacts/conversation-loading.png" });
  await page.evaluate(() => (window as any).finishMessageLoad());
  await expect(page.getByText("Message 0", { exact: true })).toBeVisible();
  await view.locator(".detail-reader").evaluate((element) => {
    element.scrollTop = element.scrollHeight;
  });
  await expect(
    view.getByText("Loading messages…", { exact: true }),
  ).toBeVisible();
  await expect(view.locator(".loading-region")).not.toHaveAttribute(
    "aria-busy",
    "true",
  );
  await expect(view.getByText("Message 39", { exact: true })).toBeVisible();
  await expect(view.locator(".session-turns")).toHaveCSS("mask-image", "none");
  await page.evaluate(() => (window as any).finishMessageLoad());
  await view.locator(".detail-reader").evaluate((element) => {
    element.scrollTop = element.scrollHeight;
  });
  await expect(page.getByText("Message 79", { exact: true })).toBeVisible();
});

const more = (page: Page) =>
  page.getByRole("button", { name: "More resource actions", exact: true });
const menu = (page: Page) =>
  page.getByRole("menu", { name: "More resource actions", exact: true });
const calls = (page: Page, name: string) =>
  page.evaluate(
    (name) =>
      (window as any).invokeCalls
        .filter((call: { name: string }) => call.name === name)
        .map((call: { args: unknown }) => call.args),
    name,
  );

const reviewedSession = (conflictId?: string) => ({
  id: "session-c",
  sessionSnapshot: {
    ...(conflictId && { conflictId }),
    reviewed: {
      projectId: "one",
      resourceId: "session-c",
      source: "codex",
      files: [{ path: "session.jsonl", hash: "hash" }],
    },
  },
});

const reviewedSessionExport = (path: string, conflictId?: string) => ({
  ...reviewedSession(conflictId),
  path,
});

for (const [width, height, memberCatalog] of [
  [1160, 800, "cached"],
  [900, 640, "fetch"],
] as const)
  test(`member names appear across collection tabs at ${width}px`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    await detailFixture(page, { memberCatalog });
    await expect(page.locator(".home-updates-list")).toContainText(
      "Updated by Mira Shah",
    );
    await expect(page.locator(".home-updates-list")).toContainText(
      "Updated by Saket Rao (you)",
    );
    for (const [collection, title, author] of [
      ["Memories", "Architecture notes", "Mira Shah"],
      ["Skills", "Review checklist", "Saket Rao (you)"],
      ["Sessions", "Shared planning", "Mira Shah"],
      ["Plans", "Claude release plan", "Saket Rao (you)"],
    ]) {
      await page
        .getByRole("button", { name: new RegExp(`^${collection} \\d`) })
        .click();
      if (collection !== "Skills") {
        const row = page.getByRole("row").filter({
          has: page.getByRole("button", { name: title, exact: true }),
        });
        if (collection === "Plans" && memberCatalog === "fetch")
          await expect(row.locator(".index-table-person")).toHaveCount(0);
        else
          await expect(row.locator(".index-table-person")).toHaveAttribute(
            "title",
            author,
          );
      }
      await page
        .getByRole("button", {
          name: collection === "Skills" ? new RegExp(`^${title}`) : title,
          exact: collection !== "Skills",
        })
        .click();
      if (width === 900)
        await expect(page.locator(".detail-meta")).toContainText(
          `Updated by ${author}`,
        );
      else
        await expect(page.locator(".detail-facts dd").first()).toHaveText(
          author,
        );
      await expect(page.locator("body")).not.toContainText(
        "11111111-1111-4111-8111-111111111111",
      );
      await expect(page.locator("body")).not.toContainText(
        "22222222-2222-4222-8222-222222222222",
      );
    }
    await page.screenshot({ path: `artifacts/member-names-${width}.png` });
    await page.locator(".workspace-header .sync-status").click();
    const panel = page.getByRole("dialog", {
      name: "Sync status and notifications",
      exact: true,
    });
    await expect(panel).toBeVisible();
    await expect(panel).not.toContainText(
      "11111111-1111-4111-8111-111111111111",
    );
    await expect(panel).not.toContainText(
      "22222222-2222-4222-8222-222222222222",
    );
    await page.keyboard.press("Escape");
    if (memberCatalog === "cached")
      expect(await calls(page, "governance_command")).toEqual([]);
    await page.getByRole("button", { name: "Settings", exact: true }).click();
    await page.getByRole("button", { name: "Members", exact: true }).click();
    await expect(
      page
        .getByRole("region", { name: "Settings", exact: true })
        .getByRole("list"),
    ).toContainText("Saket Rao");
  });

test("author sorting follows displayed member names", async ({ page }) => {
  await detailFixture(page, { memberCatalog: "cached" });
  await page.getByRole("button", { name: /^Memories \d/ }).click();
  await page.getByRole("button", { name: /^Sort/ }).click();
  await page
    .getByRole("menuitemradio", { name: "Updated by", exact: true })
    .click();
  await expect
    .poll(() =>
      page
        .locator(".index-table-person")
        .evaluateAll((people) =>
          people.map((person) => person.getAttribute("title")),
        ),
    )
    .toEqual(["Mira Shah", "Saket Rao (you)"]);
});

test("unavailable member names use readable fallbacks", async ({ page }) => {
  await detailFixture(page, { memberCatalog: "unavailable" });
  await page.getByRole("button", { name: /^Memories \d/ }).click();
  await expect
    .poll(() =>
      page
        .locator(".index-table-person")
        .evaluateAll((people) =>
          people.map((person) => person.getAttribute("title")),
        ),
    )
    .toEqual(["You", "Member 22222222"]);
  await expect(page.locator("body")).not.toContainText(
    "22222222-2222-4222-8222-222222222222",
  );
});

test("late member lookups cannot replace names in another project", async ({
  page,
}) => {
  await detailFixture(page, {
    memberCatalog: "fetch",
    slowMemberCatalog: true,
  });
  await page.waitForFunction(
    () => typeof (window as any).finishMemberCatalog === "function",
  );
  await page
    .getByRole("combobox", { name: "Select project", exact: true })
    .click();
  await page.getByRole("option", { name: "Studio", exact: true }).click();
  await expect(page.locator(".home-updates-list")).toContainText(
    "Updated by Studio account (you)",
  );
  await page.evaluate(() => (window as any).finishMemberCatalog());
  await expect(page.locator(".home-updates-list")).not.toContainText(
    "Saket Rao",
  );
  await expect(page.locator(".home-updates-list")).toContainText(
    "Studio account (you)",
  );
});

test("a conflict panel sits above the session content with its actions", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  const conflict = page.locator(".conflict");
  await expect(conflict).toContainText("Two session versions need a choice.");
  const conversation = page.getByLabel("Conversation", { exact: true });
  await expect(conversation).toContainText("Session conversation");
  const [panel, content] = await Promise.all([
    conflict.boundingBox(),
    conversation.boundingBox(),
  ]);
  expect(panel!.y + panel!.height).toBeLessThanOrEqual(content!.y);
  const shared = conflict.getByRole("button", { name: "View shared version" });
  const incoming = conflict.getByRole("button", {
    name: "View incoming version",
  });
  await expect(conflict).toHaveCSS("background-color", "rgb(18, 18, 18)");
  await expect(conflict).toHaveCSS("border-top-left-radius", "12px");
  await expect(incoming).toHaveCSS("background-color", "rgb(28, 28, 28)");
  await expect(shared).toHaveAttribute("aria-pressed", "true");
  await incoming.click();
  await expect(incoming).toHaveAttribute("aria-pressed", "true");
  await expect
    .poll(() => calls(page, "session_messages"))
    .toContainEqual(
      expect.objectContaining({ id: "session-c", conflictId: "conflict-1" }),
    );
  await expect(
    conflict.getByRole("button", { name: "Create copy", exact: true }),
  ).toBeDisabled();
  await conflict
    .getByRole("button", { name: "Keep local", exact: true })
    .click();
  await conflict.getByRole("button", { name: "Override", exact: true }).click();
  await expect
    .poll(() => calls(page, "session_action"))
    .toEqual([
      {
        id: "session-c",
        action: "keep",
        conflictId: "conflict-1",
        selected: "current",
      },
      {
        id: "session-c",
        action: "override",
        conflictId: "conflict-1",
        selected: "candidate",
      },
    ]);
});

test("a consumer reads a session conflict but can’t resolve or copy it", async ({
  page,
}) => {
  await detailFixture(page, { knowledgeRole: "consumer" });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  const conflict = page.locator(".conflict");
  await expect(conflict).toContainText("Two session versions conflict.");
  await expect(
    conflict.getByText(
      "You can view either version. To decide which one to keep, ask the project’s Owner or an Admin to make you a contributor.",
      { exact: true },
    ),
  ).toBeVisible();
  await expect(conflict).toContainText(
    "You’re a consumer in this project. You can read and post in the Inbox, but not publish.",
  );
  await expect(conflict.getByRole("button")).toHaveText([
    "View shared version",
    "View incoming version",
  ]);
  await conflict
    .getByRole("button", { name: "View incoming version", exact: true })
    .click();
  await expect
    .poll(() => calls(page, "session_messages"))
    .toContainEqual(
      expect.objectContaining({ id: "session-c", conflictId: "conflict-1" }),
    );
  expect(await calls(page, "session_action")).toEqual([]);
});

test("reader downloads pin the selected session version in its buttons and menus", async ({
  page,
}) => {
  const path = "/test/export/reviewed.zip";
  await detailFixture(page, { savePath: path });
  await openSession(page);
  await page
    .getByRole("button", { name: "Download session", exact: true })
    .click();
  const wanted = [reviewedSessionExport(path)];
  await expect.poll(() => calls(page, "export_bundle")).toEqual(wanted);

  await page.getByRole("button", { name: "View incoming version" }).click();
  const candidate = reviewedSessionExport(path, "conflict-1");
  const detail = page.getByLabel("Session details", { exact: true });
  const nestedDownload = page.getByRole("menuitem", {
    name: "Download session (.zip)…",
    exact: true,
  });
  await more(page).click();
  await menu(page)
    .getByRole("menuitem", { name: "More actions" })
    .press("ArrowRight");
  await nestedDownload.click();
  wanted.push(candidate);
  await expect.poll(() => calls(page, "export_bundle")).toEqual(wanted);

  await detail
    .getByRole("button", { name: "View incoming version" })
    .press("Shift+F10");
  await page
    .getByRole("menuitem", { name: "More actions" })
    .press("ArrowRight");
  await nestedDownload.click();
  wanted.push(candidate);
  await expect.poll(() => calls(page, "export_bundle")).toEqual(wanted);

  await more(page).click();
  await menu(page)
    .getByRole("menuitem", { name: "Continue or fork in…" })
    .click();
  const launcher = page.getByRole("dialog", {
    name: "Continue or fork session",
  });
  await launcher
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await nestedDownload.click();
  wanted.push(candidate);
  await expect.poll(() => calls(page, "export_bundle")).toEqual(wanted);
});

test("Plans supports both providers, Markdown, editor actions, and search", async ({
  page,
}) => {
  await detailFixture(page);
  await expect(page.getByRole("button", { name: /^Plans/ })).toBeVisible();
  await page.getByRole("button", { name: /^Plans/ }).click();
  await expect(heading(page)).toHaveText("Plans");
  const index = page.getByRole("region", { name: "plans", exact: true });
  await expect(
    index.getByRole("button", {
      name: "Codex implementation plan",
      exact: true,
    }),
  ).toBeVisible();
  await expect(
    index.getByRole("button", { name: "Claude release plan", exact: true }),
  ).toBeVisible();
  await page
    .getByRole("searchbox", { name: "Search plans" })
    .fill("implementation");
  await expect(
    index.getByRole("button", { name: "Claude release plan", exact: true }),
  ).toHaveCount(0);
  await index
    .getByRole("button", { name: "Codex implementation plan", exact: true })
    .click();
  const detail = page.getByRole("region", { name: "Plan details" });
  await expect(
    detail.getByRole("heading", { name: "Plan steps" }),
  ).toBeVisible();
  await expect(detail.getByRole("checkbox", { name: "Design" })).toBeChecked();
  await page.screenshot({ path: test.info().outputPath("plans-reader.png") });
  await detail
    .getByRole("button", { name: "Open in editor", exact: true })
    .click();
  expect(await calls(page, "open_editor")).toContainEqual({
    id: "plan-codex",
    file: "content.md",
  });
  const moreActions = detail.getByRole("button", {
    name: "More resource actions",
  });
  await moreActions.click();
  const dropdown = page.getByRole("menu", { name: "More resource actions" });
  const actions = await dropdown.getByRole("menuitem").allTextContents();
  await expect(
    dropdown.getByRole("menuitem", { name: "Copy link", exact: true }),
  ).toBeVisible();
  await dropdown
    .getByRole("menuitem", { name: "More actions", exact: true })
    .press("ArrowRight");
  const submenu = page.getByRole("menu", { name: "More actions", exact: true });
  await expect(submenu.getByRole("menuitem")).toHaveText([
    "Export ZIP…",
    "Show in Finder",
    "Copy local path",
  ]);
  await page.keyboard.press("Escape");
  await expect(dropdown).toHaveCount(0);

  const inspections = await calls(page, "inspect_resource");
  const planSteps = detail.getByRole("heading", { name: "Plan steps" });
  await planSteps.click({ button: "right" });
  const contextMenu = page.getByRole("menu", {
    name: "plan actions",
    exact: true,
  });
  await expect(contextMenu.getByRole("menuitem")).toHaveText(actions);
  await expect(planSteps).toBeVisible();
  expect(await calls(page, "inspect_resource")).toEqual(inspections);
  await contextMenu
    .getByRole("menuitem", { name: "More actions", exact: true })
    .hover();
  await expect(submenu.getByRole("menuitem")).toHaveText([
    "Export ZIP…",
    "Show in Finder",
    "Copy local path",
  ]);
  await page.screenshot({ path: test.info().outputPath("64-menu.png") });
  await page.keyboard.press("Escape");
  await moreActions.click();
  await page
    .getByRole("menuitem", { name: "Show Markdown", exact: true })
    .click();
  await expect(
    detail.getByRole("group", { name: "Markdown source" }),
  ).toContainText("- [x] Design");
  await detail
    .getByRole("button", { name: "More resource actions", exact: true })
    .click();
  await page
    .getByRole("menuitem", { name: "Compare with previous revision" })
    .click();
  await expect(detail.locator(".diff-card")).toContainText("Old content");
  await page
    .getByRole("button", { name: "Back to Plans", exact: true })
    .click();
  await page
    .getByRole("searchbox", { name: "Search plans" })
    .fill("Claude release plan");
  await page
    .getByRole("button", { name: "Claude release plan", exact: true })
    .click();
  await expect(
    page.getByRole("region", { name: "Plan details" }).locator("h2").first(),
  ).toHaveText("Claude release plan");
  await expect(heading(page)).toHaveText("Plans");
  const axe = await new AxeBuilder({ page })
    .include(".resource-detail")
    .analyze();
  expect(axe.violations).toEqual([]);
});

test("another owner's session shows the copy note and hides Remove from history", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Shared planning", exact: true })
    .click();
  const view = page.locator(".session-view");
  await expect(view.locator(".detail-info-note")).toHaveText(
    "Resuming saves your continuation as a copy.",
  );
  await expect(
    page.getByRole("button", {
      name: "Fork and open in Claude Desktop",
      exact: true,
    }),
  ).toBeVisible();
  await more(page).click();
  await expect(menu(page)).not.toContainText("Continue in Codex");
  await expect(menu(page)).toContainText("Create copy");
  await expect(menu(page)).not.toContainText("Export ZIP");
  await expect(menu(page)).not.toContainText("Remove from history");
  await page.keyboard.press("Escape");
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await expect(page.getByRole("menu", { name: "Open session" })).toContainText(
    "Continue in Codex",
  );
  await expect(page.getByRole("menu", { name: "Open session" })).toContainText(
    "Download session (.zip)…",
  );
  await page.keyboard.press("Escape");
  await page
    .getByRole("button", { name: "Back to Sessions", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  await expect(view.locator(".detail-info-note")).toHaveCount(0);
  await more(page).click();
  await expect(menu(page)).not.toContainText("Continue in Claude");
  await expect(menu(page)).toContainText("Remove from history");
});

test("ZIP export sits in Skill info for skills and moves into the session launcher", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Memories/ }).click();
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
  await more(page).click();
  await expect(menu(page)).toContainText("Copy link");
  await expect(menu(page)).toContainText("Show Markdown");
  await expect(menu(page)).not.toContainText("Export ZIP");
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: /^Skills/ }).click();
  await page
    .locator(".index-table tbody tr")
    .filter({ hasText: "Review checklist" })
    .click();
  const skillInfo = page.getByRole("complementary", {
    name: "Skill information",
  });
  await expect(
    skillInfo.getByRole("button", { name: "Export ZIP", exact: true }),
  ).toBeVisible();
  await expect(
    skillInfo.getByRole("button", { name: "Copy skill link", exact: true }),
  ).toBeVisible();
  await expect(
    page.locator(".resource-detail--skill").getByRole("button", {
      name: "More resource actions",
    }),
  ).toHaveCount(0);
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  await more(page).click();
  await expect(menu(page)).not.toContainText("Export ZIP");
  await page.keyboard.press("Escape");
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await expect(
    page.getByRole("menuitem", { name: "Download session (.zip)…" }),
  ).toBeVisible();
});

test("Copy link in the resource menu confirms with a toast and restores focus", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Memories/ }).click();
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
  await more(page).click();
  const copy = menu(page).getByRole("menuitem", {
    name: "Copy link",
    exact: true,
  });
  await copy.click();
  await expect(menu(page)).toHaveCount(0);
  await expect(
    page.getByRole("status").filter({ hasText: "Link copied" }),
  ).toBeVisible();
  await expect(more(page)).toBeFocused();
  expect(await page.evaluate(() => (window as any).copiedText)).toBe(
    "orka://project/one/memory-a",
  );
});

for (const size of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`action popovers preserve selection, focus and reduced motion at ${size.width}`, async ({
    page,
  }) => {
    await page.setViewportSize(size);
    await detailFixture(page);
    await page.getByRole("button", { name: /^Memories/ }).click();
    await page.evaluate(() => {
      const fadeOuts: string[] = ((window as any).fadeOuts = []);
      const record = (element: Element) => {
        const style = getComputedStyle(element);
        if (style.animationName === "overlay-fade-out")
          fadeOuts.push(
            `${element.getAttribute("aria-label")} ${style.animationDuration}`,
          );
      };
      // A closed menu or popover leaves an inert copy that fades out.
      new MutationObserver((records) => {
        for (const { addedNodes } of records)
          for (const node of addedNodes)
            if (node instanceof Element && node.matches("[inert]"))
              for (const overlay of node.querySelectorAll(
                '[role="menu"], [role="dialog"]',
              ))
                record(overlay);
      }).observe(document.body, { childList: true });
    });
    const fadeOuts = (): Promise<string[]> =>
      page.evaluate(() => (window as any).fadeOuts);
    const sort = page.getByRole("button", { name: /^Sort/ });
    await sort.click();
    await page
      .getByRole("menuitemradio", { name: "Name", exact: true })
      .click();
    await expect(page.getByRole("menu")).toHaveCount(0);
    await expect(sort).toContainText("Name");
    await expect(sort).toBeFocused();

    await page.getByRole("button", { name: /^Skills/ }).click();
    await page
      .locator(".index-table tbody tr")
      .filter({ hasText: "Review checklist" })
      .click();
    if (size.width === 900) {
      const files = page.getByRole("button", { name: "Files, 2" });
      const filesMenu = page.getByRole("dialog", {
        name: "Files",
        exact: true,
      });
      await files.click();
      await expect(filesMenu).toHaveCSS("animation-name", "none");
      await filesMenu
        .getByRole("button", { name: "references/tokens.md" })
        .click();
      await expect(filesMenu).toHaveCount(0);
      expect(await fadeOuts()).toContain("Files 0.05s");
      await expect(files).toBeFocused();
    } else {
      await page
        .getByRole("complementary", { name: "Skill information" })
        .getByRole("button", { name: "references/tokens.md" })
        .click();
    }
    await expect
      .poll(() => calls(page, "inspect_resource"))
      .toContainEqual(
        expect.objectContaining({ file: "references/tokens.md" }),
      );
    await page
      .getByRole("button", { name: "Back to Skills", exact: true })
      .click();
    await page.getByRole("button", { name: /^Memories/ }).click();
    await page
      .getByRole("button", { name: "Design decisions", exact: true })
      .click();

    await more(page).press("Enter");
    await expect(menu(page)).toHaveCSS("animation-name", "none");
    let exits = (await fadeOuts()).length;
    await page.keyboard.press("Escape");
    await expect(menu(page)).toHaveCount(0);
    await expect(more(page)).toBeFocused();
    await expect
      .poll(async () => (await fadeOuts()).slice(exits))
      .toEqual(["More resource actions 0.05s"]);
    await more(page).click();
    await expect(menu(page)).toHaveCSS("animation-name", "none");
    exits = (await fadeOuts()).length;
    await page.keyboard.press("Escape");
    await expect(menu(page)).toHaveCount(0);
    await expect
      .poll(async () => (await fadeOuts()).slice(exits))
      .toEqual(["More resource actions 0.05s"]);

    exits = (await fadeOuts()).length;
    await page.emulateMedia({ reducedMotion: "reduce" });
    await more(page).click();
    await expect(menu(page)).toHaveCSS("animation-name", "none");
    await menu(page).getByRole("menuitem", { name: "Show Markdown" }).click();
    await expect(menu(page)).toHaveCount(0);
    await expect(more(page)).toBeFocused();
    expect(await fadeOuts()).toHaveLength(exits);
  });
}

test("switching project clears the index filters", async ({ page }) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Memories/ }).click();
  const search = page.getByRole("searchbox", { name: "Search memories" });
  const rows = page.locator(".index-table tbody tr");
  await search.fill("archi");
  await page.getByRole("button", { name: /^Filter/ }).click();
  await page.getByRole("menuitem", { name: "Agent" }).click();
  await page
    .getByRole("menuitemcheckbox", { name: "Claude", exact: true })
    .click();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(rows).toHaveCount(1);
  const selector = page.getByRole("combobox", { name: "Select project" });
  await selector.click();
  await page.getByRole("option", { name: "Studio" }).click();
  await expect(heading(page)).toHaveText("Memories");
  await selector.click();
  await page.getByRole("option", { name: "Orka" }).click();
  await expect(search).toHaveValue("");
  await expect(page.getByRole("group", { name: "Active filters" })).toHaveCount(
    0,
  );
  await expect(rows).toHaveCount(2);
});

test("a project-only deep link shows that project's index instead of the open detail", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Memories/ }).click();
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
  await expect(page.locator(".resource-detail--memory")).toBeVisible();
  await page.evaluate(() =>
    (window as any).reviewDeepLink({ payload: ["orka://project/two"] }),
  );
  await expect(
    page.getByRole("combobox", { name: "Select project" }),
  ).toContainText("Studio");
  await expect(page.locator(".resource-detail")).toHaveCount(0);
  await expect(page.locator(".resource-index")).toBeVisible();
  await expect(heading(page)).toHaveText("Memories");
});

test("Home recent rows and collection rows open the reading view", async ({
  page,
}, info) => {
  await detailFixture(page);
  for (const width of [1160, 900]) {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await expect(
      page.getByRole("region", { name: "Project totals" }).locator("strong"),
    ).toHaveText(["2", "1", "2", "2"]);
    await page.screenshot({ path: info.outputPath(`home-${width}.png`) });
  }
  await page.setViewportSize({ width: 1160, height: 800 });
  await page
    .getByRole("region", { name: "Recent Updates" })
    .getByRole("button", { name: /^Design decisions/ })
    .click();
  const view = page.locator(".resource-detail--memory");
  await expect(view.locator("h2").first()).toHaveText("Design decisions");
  await expect(heading(page)).toHaveText("Memories");
  await page
    .getByRole("button", { name: "Back to Memories", exact: true })
    .click();
  await page.getByRole("button", { name: /^Skills/ }).click();
  await page.getByRole("button", { name: /^Review checklist/ }).click();
  await expect(page.locator(".resource-detail--skill h2").first()).toHaveText(
    "Review checklist",
  );
  await expect(heading(page)).toHaveText("Skills");
  await expect(
    page.getByRole("button", { name: "Back to Skills", exact: true }),
  ).toBeVisible();
});

test("resource details explain the signed-in user's held changes", async ({
  page,
}, info) => {
  await detailFixture(page, { changeEvidence: true });
  await page.getByRole("button", { name: /^Memories/ }).click();
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
  await expect(
    page.getByText("Change evidence 0/2. No source confirms either version."),
  ).toBeVisible();
  await expect(
    page.getByText("A cited memory supports one version."),
  ).toHaveCount(0);
  for (const width of [1160, 900]) {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await page.screenshot({
      path: info.outputPath(`memory-evidence-${width}.png`),
    });
  }
  await page.getByRole("button", { name: /^Skills/ }).click();
  await page.getByRole("button", { name: /^Review checklist/ }).click();
  await expect(
    page.getByText(
      "Change evidence 1/2. A combined version still needs verification.",
    ),
  ).toBeVisible();
  for (const width of [900, 1160]) {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await page.screenshot({
      path: info.outputPath(`skill-evidence-${width}.png`),
    });
  }
});

test("Back returns focus to the opened row, or to the search field when filtered out", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Memories/ }).click();
  const row = page.getByRole("button", {
    name: "Design decisions",
    exact: true,
  });
  await row.focus();
  await page.keyboard.press("Enter");
  const back = page.getByRole("button", {
    name: "Back to Memories",
    exact: true,
  });
  await expect(back).toBeVisible();
  await back.focus();
  await page.keyboard.press("Enter");
  await expect(row).toBeFocused();
  const search = page.getByRole("searchbox", { name: "Search memories" });
  await search.fill("archi");
  await expect(row).toHaveCount(0);
  await page.evaluate(() =>
    (window as any).reviewDeepLink({
      payload: ["orka://project/one/memory-a"],
    }),
  );
  await expect(page.locator(".resource-detail--memory h2").first()).toHaveText(
    "Design decisions",
  );
  await page
    .getByRole("button", { name: "Back to Memories", exact: true })
    .click();
  await expect(search).toBeFocused();
  await expect(search).toHaveValue("archi");
});

test("the skill reader keeps the document heading order beside its rail", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Skills/ }).click();
  await page
    .locator(".index-table tbody tr")
    .filter({ hasText: "Review checklist" })
    .click();
  const view = page.locator(".resource-detail--skill");
  await expect(view).toContainText("Some content");
  await expect(
    view.getByRole("complementary", { name: "Skill information" }),
  ).toBeVisible();
  const accessibility = await new AxeBuilder({ page })
    .include(".resource-detail--skill")
    .withRules(["heading-order"])
    .analyze();
  expect(accessibility.violations).toEqual([]);
});

test("the sidebar collapses and expands while a detail is open", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Memories/ }).click();
  const toggle = page.locator(".sidebar-toggle");
  const indexToggle = (await toggle.boundingBox())!;
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
  const back = page.getByRole("button", { name: "Back to Memories" });
  await expect(back).toBeVisible();
  await page.mouse.move(600, 400);
  await expect(toggle).toHaveCSS("opacity", "1");
  const detailToggle = (await toggle.boundingBox())!;
  expect(detailToggle).toEqual(indexToggle);
  expect((await back.boundingBox())!.x).toBe(
    detailToggle.x + detailToggle.width + 8,
  );
  const sidebar = page.locator(".sidebar");
  await page.getByRole("button", { name: "Collapse sidebar" }).click();
  await expect(sidebar).toHaveClass(/sidebar-collapsed/);
  await expect(
    page.locator(".resource-detail--memory h2").first(),
  ).toBeVisible();
  await expect(page.locator(".resource-detail--memory")).toContainText(
    "Some content",
  );
  await page.getByRole("button", { name: "Expand sidebar" }).click();
  await expect(sidebar).not.toHaveClass(/sidebar-collapsed/);
});

test("a deep link that arrives before the first snapshot still opens the memory", async ({
  page,
}) => {
  await detailFixture(page, {
    deepLink: "orka://project/one/memory-a",
    slowSnapshot: true,
  });
  await expect(heading(page)).toHaveText("Memories");
  const view = page.locator(".resource-detail--memory");
  await expect(view.locator("h2").first()).toHaveText("Design decisions");
  await expect(view).toContainText("Some content");
});

for (const failure of ["error", "null content"] as const) {
  test(`skill summaries settle after ${failure} without repeated reads`, async ({
    page,
  }) => {
    await detailFixture(page, { skillFailure: failure });
    await page.getByRole("button", { name: /^Skills/ }).click();
    await expect
      .poll(() => page.evaluate(() => (window as any).failedSkillReads))
      .toBe(1);
    await page.getByRole("searchbox", { name: "Search skills" }).fill("review");
    await page.getByRole("button", { name: "Home", exact: true }).click();
    await page.getByRole("button", { name: /^Skills/ }).click();
    await page.waitForTimeout(200);
    expect(await page.evaluate(() => (window as any).failedSkillReads)).toBe(1);
    await expect(page.locator(".index-table tbody tr")).toContainText(
      "Review checklist",
    );
  });
}

for (const dimension of ["profile", "user", "service"] as const) {
  test(`skill summaries share pending reads without leaking across ${dimension} changes`, async ({
    page,
  }) => {
    await page.clock.install();
    await detailFixture(page, {
      skillContent: "---\nname: Original scope\n---\nOriginal instructions\n",
    });
    await page.getByRole("button", { name: /^Skills/ }).click();
    await expect(page.locator(".index-table tbody tr")).toContainText(
      "Original scope",
    );
    await page.evaluate((dimension) => {
      const w = window as any;
      const original = w.__TAURI_INTERNALS__.invoke;
      w.summaryStage = 0;
      w.pendingSummaryReads = 0;
      w.nextScopeSummaryReads = 0;
      w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
        const value = await original(name, args);
        if (name === "snapshot" && w.summaryStage > 0) {
          const next = {
            ...value,
            resources: value.resources.map((resource: any) =>
              resource.resourceId === "skill-e"
                ? {
                    ...resource,
                    revision: resource.revision + 1,
                    files: resource.files.map((file: any) =>
                      file.path === "SKILL.md"
                        ? { ...file, hash: "updated-skill-metadata" }
                        : file,
                    ),
                  }
                : resource,
            ),
          };
          if (w.summaryStage === 2) {
            if (dimension === "profile") next.profile = "another-profile";
            else if (dimension === "user") next.user = "another-user";
            else
              next.config = {
                ...next.config,
                apiUrl: "https://another-service.local",
              };
          }
          return next;
        }
        if (name === "inspect_resource" && args.id === "skill-e") {
          if (w.summaryStage === 1) {
            w.pendingSummaryReads++;
            return new Promise((resolve) => {
              w.finishOldSummary = () =>
                resolve({
                  ...value,
                  content:
                    "---\nname: Late previous scope\n---\nOld instructions\n",
                });
            });
          }
          if (w.summaryStage === 2) {
            w.nextScopeSummaryReads++;
            return {
              ...value,
              content: "---\nname: New scope\n---\nNew instructions\n",
            };
          }
        }
        return value;
      };
      w.summaryStage = 1;
    }, dimension);
    await page.clock.runFor(3100);
    await expect
      .poll(() => page.evaluate(() => (window as any).pendingSummaryReads))
      .toBe(1);
    await page.getByRole("button", { name: "Home", exact: true }).click();
    await page.getByRole("button", { name: /^Skills/ }).click();
    expect(await page.evaluate(() => (window as any).pendingSummaryReads)).toBe(
      1,
    );

    await page.evaluate(() => {
      (window as any).summaryStage = 2;
    });
    await page.clock.runFor(3100);
    await expect(page.locator(".index-table tbody tr")).toContainText(
      "New scope",
    );
    expect(
      await page.evaluate(() => (window as any).nextScopeSummaryReads),
    ).toBe(1);
    await page.evaluate(() => (window as any).finishOldSummary());
    await page.clock.runFor(100);
    await expect(page.locator(".index-table tbody tr")).toContainText(
      "New scope",
    );
    await expect(page.locator(".index-table tbody tr")).not.toContainText(
      "Late previous scope",
    );
  });
}

test("failed session pages wait for an explicit retry", async ({ page }) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.failedSessionReads = 0;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      if (name === "session_messages") {
        if (args.offset > 0 && w.failedSessionReads === 0) {
          w.failedSessionReads++;
          await new Promise((resolve) => setTimeout(resolve, 10));
          throw new Error("session page unavailable");
        }
        return {
          messages: Array.from({ length: 40 }, (_, index) => ({
            index: index + args.offset,
            role: index % 2 ? "assistant" : "user",
            text: `Message ${index + args.offset}`,
          })),
          offset: args.offset,
          total: 80,
        };
      }
      return original(name, args);
    };
  });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  await expect(page.getByText("Message 0", { exact: true })).toBeVisible();
  await page.locator(".session-view .detail-reader").evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await expect(page.getByRole("alert")).toContainText(
    "session page unavailable",
  );
  await expect(
    page.getByRole("button", { name: "Show more messages", exact: true }),
  ).toHaveCount(0);
  await page.waitForTimeout(200);
  await expect(page.getByRole("alert")).toContainText(
    "session page unavailable",
  );
  await page.getByRole("button", { name: "Retry", exact: true }).click();
  await expect(page.getByRole("alert")).toHaveCount(0);
  await page.locator(".session-view .detail-reader").evaluate((el) => {
    el.scrollTop = el.scrollHeight;
  });
  await expect(page.getByText("Message 79", { exact: true })).toBeVisible();
});

test("skill search and sorting use the displayed frontmatter name", async ({
  page,
}) => {
  await detailFixture(page, {
    skillContent:
      "---\nname: Code audit\ndescription: How we review.\n---\n# Code audit",
  });
  await page.getByRole("button", { name: /^Skills/ }).click();
  await expect(page.locator(".index-table tbody tr")).toContainText(
    "Code audit",
  );
  await page.getByRole("searchbox").fill("Code audit");
  await expect(page.locator(".index-table tbody tr")).toHaveCount(1);
  await expect(page.locator(".index-table tbody tr")).toContainText(
    "Code audit",
  );
});

test("resuming a shared session uses the floating toast and keeps the reader layout in place", async ({
  page,
}) => {
  await detailFixture(page);
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Shared planning", exact: true })
    .click();
  const header = page.locator(".workspace-header");
  const before = await header.boundingBox();
  const resume = page.getByRole("button", {
    name: "Fork and open in Claude Desktop",
    exact: true,
  });
  await resume.click();
  const toast = page.locator("[data-orka-toast]");
  await expect(toast.getByRole("status")).toHaveText(
    "Changes will save as a copy",
  );
  await expect(page.locator("main > .banner")).toHaveCount(0);
  expect(await header.boundingBox()).toEqual(before);
  await toast.getByRole("button", { name: "Dismiss", exact: true }).click();
  await expect(toast).toHaveCount(0);
  await expect(resume).toBeFocused();
});

async function openSession(page: Page, title = "Polish navigation") {
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page.getByRole("button", { name: title, exact: true }).click();
}

for (const [width, height] of [
  [1160, 800],
  [900, 640],
]) {
  test(`oversized sessions stay local and open directly to their transcript at ${width} × ${height}`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height });
    await detailFixture(page, {
      browserHandoffs: "live",
      oversizedSessions: true,
    });
    await page.getByRole("button", { name: /^Sessions/ }).click();
    const cases = [
      { id: "session-c", title: "Long maintenance session", shared: true },
      {
        id: "session-oversized",
        title: "Local release investigation",
        shared: false,
      },
    ];
    await expect(
      page
        .locator(".index-table .index-status-pill")
        .filter({ hasText: "Local transcript" }),
    ).toHaveCount(2);
    for (const { id, title, shared } of cases) {
      const row = page.getByRole("row").filter({
        has: page.getByRole("button", { name: title, exact: true }),
      });
      await expect(row.locator('[aria-label="On this Mac"]')).toBeVisible();
      await expect(
        row.getByText("Local transcript", { exact: true }),
      ).toBeVisible();
      await row
        .getByRole("button", { name: `Actions for ${title}`, exact: true })
        .click();
      await expect(
        page.getByRole("menuitem", { name: "Open", exact: true }),
      ).toBeVisible();
      await expect(
        page.getByRole("menuitem", {
          name: /Share with team|Share handoff link|Download session|Continue or fork/,
        }),
      ).toHaveCount(0);
      await page.keyboard.press("Escape");
      await row
        .getByRole("button", { name: title, exact: true })
        .press("Enter");
      const view = page.getByRole("region", { name: "Session details" });
      const reader = view.getByRole("region", { name: "Transcript text" });
      await expect(reader).toContainText(
        "First turn from the original file on this Mac.",
      );
      await expect(
        view.getByText("Local transcript", { exact: true }),
      ).toBeVisible();
      await expect(
        view.getByText("The original transcript stays on this Mac."),
      ).toBeVisible();
      await expect(
        view.getByText("Teammates can still open the last shared snapshot."),
      ).toHaveCount(shared ? 1 : 0);
      const link = view.getByRole("button", {
        name: "Copy shared snapshot link",
      });
      await expect(link).toHaveCount(shared ? 1 : 0);
      if (shared) {
        await link.click();
        expect(await page.evaluate(() => (window as any).copiedText)).toBe(
          "orka://project/one/session-c",
        );
      }
      await expect(
        view.getByRole("button", {
          name: /Download session|Choose how to open session|^Conversation$/,
        }),
      ).toHaveCount(0);
      await expect(
        new AxeBuilder({ page }).include(".session-view").analyze(),
      ).resolves.toMatchObject({ violations: [] });
      await reader.press("End");
      await expect(reader).toContainText("Final turn from the original file.");
      expect(await calls(page, "open_transcript")).toContainEqual({
        id,
        conflictId: null,
        localOriginal: true,
      });
      expect(await calls(page, "session_messages")).not.toContainEqual(
        expect.objectContaining({ id }),
      );
      const handoffLink = view.getByRole("button", {
        name: "Share handoff link…",
      });
      await handoffLink.click();
      const dialog = page.getByRole("dialog", { name: "Share handoff link" });
      await expect(
        dialog.getByText("This handoff includes conversation text only."),
      ).toBeVisible();
      await expect(
        dialog.getByRole("switch", { name: "Include tool calls" }),
      ).toBeDisabled();
      await dialog.getByRole("button", { name: "Create handoff link" }).click();
      await expect(dialog.getByRole("alert")).toContainText(
        "Test stopped after recording the request.",
      );
      expect((await calls(page, "handoff_candidates")).at(-1)).toMatchObject({
        sessionId: id,
        sessionSnapshot: { localContentRevision: `original-${id}` },
      });
      expect((await calls(page, "create_handoff")).at(-1)).toMatchObject({
        input: {
          sessionId: id,
          sessionSnapshot: {
            localContentRevision: `original-${id}`,
            conversationHash: `dialogue-${id}`,
            title,
          },
          includeToolCalls: false,
        },
      });
      await dialog.getByRole("button", { name: "Cancel" }).click();
      await expect(handoffLink).toBeFocused();
      await page.getByRole("button", { name: /^Sessions/ }).click();
      await expect(row).toBeVisible();
    }
  });
}

test("an oversized session can switch between the original, shared, and incoming transcripts", async ({
  page,
}) => {
  await detailFixture(page, { oversizedSessions: true });
  await openSession(page, "Long maintenance session");
  const view = page.getByRole("region", { name: "Session details" });
  const reader = view.getByRole("region", { name: "Transcript text" });
  const local = view.getByRole("button", {
    name: "View local transcript",
    exact: true,
  });
  const shared = view.getByRole("button", {
    name: "View shared version",
    exact: true,
  });
  const incoming = view.getByRole("button", {
    name: "View incoming version",
    exact: true,
  });
  await expect(reader).toContainText(
    "First turn from the original file on this Mac.",
  );
  await expect(local).toHaveAttribute("aria-pressed", "true");
  await expect(shared).toHaveAttribute("aria-pressed", "false");
  await expect(incoming).toHaveAttribute("aria-pressed", "false");
  await shared.click();
  await expect(reader).toContainText(
    "Last published version of this conversation.",
  );
  await expect(local).toHaveAttribute("aria-pressed", "false");
  await expect(shared).toHaveAttribute("aria-pressed", "true");
  await expect(incoming).toHaveAttribute("aria-pressed", "false");
  await incoming.click();
  await expect(reader).toContainText("Some content");
  await expect(local).toHaveAttribute("aria-pressed", "false");
  await expect(shared).toHaveAttribute("aria-pressed", "false");
  await expect(incoming).toHaveAttribute("aria-pressed", "true");
  await local.click();
  await expect(reader).toContainText(
    "First turn from the original file on this Mac.",
  );
  await expect(local).toHaveAttribute("aria-pressed", "true");
  expect(await calls(page, "open_transcript")).toEqual([
    { id: "session-c", conflictId: null, localOriginal: true },
    { id: "session-c", conflictId: null },
    { id: "session-c", conflictId: "conflict-1" },
    { id: "session-c", conflictId: null, localOriginal: true },
  ]);
});

test("an oversized compressed transcript explains how to read the original", async ({
  page,
}) => {
  await detailFixture(page, {
    oversizedSessions: true,
    oversizedReaderIssue: "oversized_transcript_compressed",
  });
  await openSession(page, "Local release investigation");
  const view = page.getByRole("region", { name: "Session details" });
  await expect(view.getByText("Transcript preview unavailable")).toBeVisible();
  await expect(
    view.getByText(
      "Open this session in Codex to read its compressed transcript.",
    ),
  ).toBeVisible();
  await expect(
    view.getByRole("button", { name: /Retry|Download session/ }),
  ).toHaveCount(0);
});

test("session web links open through the native browser command", async ({
  page,
}) => {
  const url = "https://example.test/guide?view=all#setup";
  const markdownUrl = "http://example.test/docs";
  await detailFixture(page, {
    sessionMessages: [
      url,
      `[Documentation](${markdownUrl}) and [Local notes](./notes.md).`,
    ],
  });
  await openSession(page);
  const conversation = page.getByLabel("Conversation", { exact: true });
  await conversation.getByRole("link", { name: url, exact: true }).click();
  await expect.poll(() => calls(page, "open_web_link")).toEqual([{ url }]);

  await page.setViewportSize({ width: 900, height: 640 });
  await conversation
    .getByRole("link", { name: "Documentation" })
    .press("Enter");
  await expect
    .poll(() => calls(page, "open_web_link"))
    .toEqual([{ url }, { url: markdownUrl }]);
  await expect(conversation.getByText("Local notes")).toBeVisible();
  await expect(
    conversation.getByRole("link", { name: "Local notes" }),
  ).toHaveCount(0);
});

test("a browser launch failure is visible in the session reader", async ({
  page,
}) => {
  const url = "https://example.test";
  await detailFixture(page, {
    sessionMessages: [url, "Done."],
    sessionLinkError: true,
  });
  await openSession(page);
  await page.getByRole("link", { name: url, exact: true }).click();
  await expect(
    page.locator("[data-orka-toast]").getByRole("alert"),
  ).toContainText("Couldn’t open the link in your browser.");
});

async function chooseTerminal(page: Page, name: string) {
  await page.getByRole("combobox", { name: "Terminal application" }).click();
  await page.getByRole("option", { name, exact: true }).click();
}

test("forks list flat with a marker, filter, and restore focus on nested sessions", async ({
  page,
}) => {
  await detailFixture(page, { forks: 7 });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  const rows = page.locator(".index-table tbody tr");
  for (const title of ["Fork 1", "Fork 7", "Fork 8"])
    await expect(
      page.getByRole("row", { name: new RegExp(title) }).getByRole("img", {
        name: "Forked session",
      }),
    ).toBeVisible();
  await expect(page.getByRole("button", { name: /^Expand/ })).toHaveCount(0);
  await page.getByRole("button", { name: "Fork 8", exact: true }).click();
  await expect(
    page.getByRole("button", { name: "Open in Codex", exact: true }),
  ).toBeVisible();
  await page.getByRole("button", { name: "Back to Sessions" }).click();
  await expect(
    page.getByRole("button", { name: "Fork 8", exact: true }),
  ).toBeFocused();
  await page.getByRole("button", { name: /^Filter/ }).click();
  await page.getByRole("menuitem", { name: "Type" }).click();
  await page
    .getByRole("menuitemcheckbox", { name: "Originals", exact: true })
    .click();
  await page.keyboard.press("Escape");
  await page.keyboard.press("Escape");
  await expect(page.getByRole("img", { name: "Forked session" })).toHaveCount(
    0,
  );
  await page
    .getByRole("group", { name: "Active filters" })
    .getByRole("button", { name: "Remove Type filter" })
    .click();
  await page.getByRole("searchbox").fill("Fork 7");
  await expect(rows).toHaveCount(1);
  await expect(
    page.getByRole("button", { name: "Fork 7", exact: true }),
  ).toBeVisible();
});

test("opening retains the existing fork and only the explicit action creates another", async ({
  page,
}) => {
  await detailFixture(page, { forks: 0, offline: true });
  await openSession(page);
  await page
    .getByRole("button", { name: "Fork and open in Codex", exact: true })
    .click();
  await expect(
    page.getByRole("button", { name: "Open in Codex", exact: true }),
  ).toBeEnabled();
  await page
    .getByRole("button", { name: "Open in Codex", exact: true })
    .click();
  await page.getByRole("button", { name: "Back to Sessions" }).click();
  await page.getByRole("button", { name: "Fork 1", exact: true }).click();
  await page
    .getByRole("button", { name: "Open in Codex", exact: true })
    .click();
  await expect.poll(() => calls(page, "resume_session")).toHaveLength(3);
  expect((await calls(page, "resume_session")).at(-1)).toEqual({
    id: "fork-1",
    tool: "codex",
    destination: "desktop",
  });
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await page
    .getByRole("menuitem", {
      name: /^Fork and open in Codex$/,
    })
    .click();
  await expect.poll(() => calls(page, "resume_session")).toHaveLength(4);
  expect((await calls(page, "resume_session")).at(-1)).toEqual({
    id: "fork-1",
    tool: "codex",
    destination: "desktop",
    fork: true,
  });
  await page.getByRole("button", { name: "Back to Sessions" }).click();
  await expect(page.getByRole("img", { name: "Forked session" })).toHaveCount(
    2,
  );
});

test("a chosen terminal is saved as the default for every session", async ({
  page,
}) => {
  await detailFixture(page, { cliOrigin: true });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await chooseTerminal(page, "iTerm2");
  await expect
    .poll(() => calls(page, "set_session_terminal"))
    .toEqual([{ destination: "iterm2" }]);
  await page
    .getByRole("menuitem", { name: /^(Open|Fork) in Codex CLI/ })
    .first()
    .click();
  expect((await calls(page, "resume_session")).at(-1)).toMatchObject({
    tool: "codex",
    destination: "iterm2",
  });
});

test("a saved terminal is the default terminal for another session", async ({
  page,
}) => {
  await detailFixture(page, { savedTerminal: "iterm2" });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await expect(
    page.getByRole("combobox", { name: "Terminal application" }),
  ).toHaveText("iTerm2");
  await page
    .getByRole("menuitem", { name: /^(Open|Fork) in Codex CLI/ })
    .first()
    .click();
  expect((await calls(page, "resume_session")).at(-1)).toMatchObject({
    tool: "codex",
    destination: "iterm2",
  });
  expect(await calls(page, "set_session_terminal")).toEqual([]);
});

test("a terminal choice that cannot be saved reports the error", async ({
  page,
}) => {
  await detailFixture(page, { cliOrigin: true, terminalSaveError: true });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await chooseTerminal(page, "Warp");
  const toast = page.locator("[data-orka-toast]");
  await expect(toast.getByRole("alert")).toHaveText(
    "Couldn’t complete this action",
  );
  // Check the unsaved choice before clicking outside the terminal menu.
  await expect(
    page.getByRole("combobox", { name: "Terminal application" }),
  ).toHaveText("Warp");
  await toast.getByRole("button", { name: "View details" }).click();
  await expect(
    page.getByText("Couldn’t save the terminal choice"),
  ).toBeVisible();
});

test("explicit forks can use the selected terminal without changing the opening default", async ({
  page,
}) => {
  await detailFixture(page, { forks: 1 });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await chooseTerminal(page, "Warp");
  await page
    .getByRole("menuitem", {
      name: /^Fork and open in Codex CLI$/,
    })
    .click();
  expect((await calls(page, "resume_session")).at(-1)).toEqual({
    id: "session-c",
    tool: "codex",
    destination: "warp",
    fork: true,
  });
  await expect(
    page.getByRole("button", { name: "Open in Codex", exact: true }),
  ).toBeEnabled();
});

for (const viewport of [
  { width: 1160, height: 800 },
  { width: 900, height: 640 },
]) {
  test(`fork rows fit and remain accessible at ${viewport.width}×${viewport.height}`, async ({
    page,
  }) => {
    await page.setViewportSize(viewport);
    await page.emulateMedia({ reducedMotion: "reduce" });
    await detailFixture(page, { forks: 3 });
    await page.getByRole("button", { name: /^Sessions/ }).click();
    await expect(page.getByRole("img", { name: "Forked session" })).toHaveCount(
      4,
    );
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    const results = await new AxeBuilder({ page })
      .include(".index-table")
      .analyze();
    expect(results.violations).toEqual([]);
    await page.screenshot({
      path: `artifacts/fork-list-${viewport.width}.png`,
    });
  });
}

for (const [title, tool, label] of [
  ["Polish navigation", "codex", "Codex"],
  ["Shared planning", "claude", "Claude Desktop"],
] as const) {
  test(`session launcher preserves the ${tool} default across every terminal destination`, async ({
    page,
  }) => {
    await detailFixture(page);
    await openSession(page, title);
    const primary = page.getByRole("button", {
      name: `Fork and open in ${label}`,
      exact: true,
    });
    await expect(primary).toBeEnabled();
    await expect(primary).toHaveText(`Fork and open in ${label}`);
    await primary.click();
    for (const [name, destination] of [
      ["Terminal", "terminal"],
      ["Warp", "warp"],
      ["iTerm2", "iterm2"],
    ]) {
      await page
        .getByRole("button", { name: "Choose how to open session" })
        .click();
      await chooseTerminal(page, name);
      await page
        .getByRole("menuitem", {
          name: new RegExp(
            `^Fork in ${tool === "claude" ? "Claude Code CLI" : "Codex CLI"}`,
          ),
        })
        .click();
      await expect(
        page.getByRole("menu", { name: "Open session" }),
      ).toHaveCount(0);
      await expect(primary).toBeEnabled();
      expect((await calls(page, "resume_session")).at(-1)).toEqual({
        id: tool === "codex" ? "session-c" : "session-m",
        tool,
        destination,
      });
    }
    await primary.click();
    await expect.poll(() => calls(page, "resume_session")).toHaveLength(5);
    expect((await calls(page, "resume_session")).at(-1)).toEqual({
      id: tool === "codex" ? "session-c" : "session-m",
      tool,
      destination: "desktop",
    });
  });
}

test("session destinations render icons provided by the local app discovery", async ({
  page,
}) => {
  const appIcons = Object.fromEntries(
    ["codex", "claude", "terminal", "warp", "iterm2"].map((app) => [
      app,
      `data:image/svg+xml,${encodeURIComponent(`<svg xmlns="http://www.w3.org/2000/svg" width="32" height="32"><title>${app}</title><rect width="32" height="32" fill="white"/></svg>`)}`,
    ]),
  );
  await detailFixture(page, { appIcons });
  await openSession(page);
  const primary = page.getByRole("button", {
    name: "Fork and open in Codex",
    exact: true,
  });
  await expect(primary.locator("img")).toHaveAttribute("src", appIcons.codex);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  for (const [label, app] of [
    ["Fork in Codex Default", "codex"],
    ["Fork in Codex CLI", "terminal"],
    ["Continue in Claude Code CLI…", "terminal"],
    ["Continue in Claude Desktop…", "claude"],
  ]) {
    const image = page
      .getByRole("menuitem", { name: label, exact: true })
      .locator("img");
    await expect(image).toHaveAttribute("src", appIcons[app]);
    await expect
      .poll(() =>
        image.evaluate((element: HTMLImageElement) => element.naturalWidth),
      )
      .toBe(32);
  }
  await chooseTerminal(page, "Warp");
  await page.evaluate(() => {
    const image = document.querySelector(
      '.session-launcher-popover button img[src*="warp"]',
    );
    image?.dispatchEvent(new Event("error"));
  });
  const warp = page.getByRole("menuitem", {
    name: "Fork in Codex CLI",
    exact: true,
  });
  await expect(warp.locator("img")).toHaveCount(0);
  await warp.click();
  expect((await calls(page, "resume_session")).at(-1)).toEqual({
    id: "session-c",
    tool: "codex",
    destination: "warp",
  });
});

test("cross-provider continuation is labeled as new context and routes to the other desktop app", async ({
  page,
}) => {
  await detailFixture(page);
  for (const [title, tool, other] of [
    ["Polish navigation", "claude", "Claude Desktop"],
    ["Shared planning", "codex", "Codex"],
  ]) {
    await openSession(page, title);
    await page
      .getByRole("button", { name: "Choose how to open session" })
      .click();
    const handoff = page.getByRole("menuitem", {
      name: new RegExp(`^Continue in ${other}…`),
    });
    await expect(handoff).toHaveAccessibleDescription(
      "Starts a new conversation with this session’s context",
    );
    await handoff.click();
    await expect
      .poll(() => calls(page, "resume_session"))
      .toContainEqual({
        id: tool === "claude" ? "session-c" : "session-m",
        tool,
        destination: "desktop",
      });
    await page
      .getByRole("button", { name: "Back to Sessions", exact: true })
      .click();
  }
});

for (const savePath of [null, "/test/export/session.zip"]) {
  test(`session download ${savePath ? "saves the full bundle" : "cancels cleanly"} without a connected folder`, async ({
    page,
  }) => {
    await detailFixture(page, { disconnected: true, savePath });
    await openSession(page);
    await expect(
      page.getByRole("button", { name: "Fork and open in Codex", exact: true }),
    ).toBeDisabled();
    await page
      .getByRole("button", { name: "Choose how to open session" })
      .click();
    await page
      .getByRole("menuitem", { name: "Download session (.zip)…" })
      .click();
    await expect.poll(() => calls(page, "plugin:dialog|save")).toHaveLength(1);
    await expect(
      page.getByRole("button", { name: "Choose how to open session" }),
    ).toBeEnabled();
    expect(await calls(page, "export_bundle")).toEqual(
      savePath ? [reviewedSessionExport(savePath)] : [],
    );
    expect(await calls(page, "resume_session")).toEqual([]);
    if (savePath)
      await expect(page.getByRole("status")).toContainText("Download saved");
    else await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
  });
}

test("missing default app leaves alternatives and download available", async ({
  page,
}) => {
  await detailFixture(page, { launchOptions: "missing-default" });
  await openSession(page);
  await expect(
    page.getByRole("button", {
      name: "Fork and open in Codex CLI",
      exact: true,
    }),
  ).toBeEnabled();
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  const unavailable = page.getByRole("menuitem", {
    name: "Fork in Codex",
    exact: true,
  });
  await expect(unavailable).toBeDisabled();
  await expect(unavailable).toHaveAccessibleDescription(
    "Update the desktop resume integration",
  );
  await expect(
    page.getByRole("menuitem", {
      name: /^Fork in Codex CLI/,
    }),
  ).toBeEnabled();
  await expect(
    page.getByRole("menuitem", { name: "Download session (.zip)…" }),
  ).toBeEnabled();
  await page.keyboard.press("Home");
  await expect(
    page.getByRole("menuitem", {
      name: /^Fork in Codex CLI/,
    }),
  ).toBeFocused();
  await page.keyboard.press("Escape");
  await expect(
    page.getByRole("button", { name: "Choose how to open session" }),
  ).toBeFocused();
});

test("opening the destination menu rechecks apps installed since the reader loaded", async ({
  page,
}) => {
  await detailFixture(page, { launchOptions: "missing-default" });
  await openSession(page);
  const primary = page.getByRole("button", {
    name: "Fork and open in Codex CLI",
    exact: true,
  });
  await expect(primary).toBeEnabled();
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: unknown) => {
      const result = await original(name, args);
      return name === "session_launch_options"
        ? result.map((option: any, index: number) => ({
            ...option,
            isDefault: index === 0,
            available: true,
            reason: null,
          }))
        : result;
    };
  });
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await expect(
    page.getByRole("menuitem", {
      name: "Fork in Codex Default",
      exact: true,
    }),
  ).toBeEnabled();
  await expect(
    page.getByRole("button", { name: "Fork and open in Codex", exact: true }),
  ).toBeEnabled();
  expect(await calls(page, "resume_session")).toEqual([]);
});

test("a pending launch disables both controls and prevents repeated activation", async ({
  page,
}) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: unknown) => {
      const result = await original(name, args);
      if (name === "resume_session")
        await new Promise<void>((resolve) => {
          w.finishResume = resolve;
        });
      return result;
    };
  });
  await openSession(page);
  const primary = page.getByRole("button", {
    name: "Fork and open in Codex",
    exact: true,
  });
  const trigger = page.getByRole("button", {
    name: "Choose how to open session",
  });
  await primary.click();
  await expect(primary).toBeDisabled();
  await expect(trigger).toBeDisabled();
  await page.keyboard.press("Enter");
  await page.keyboard.press("Space");
  expect(await calls(page, "resume_session")).toHaveLength(1);
  expect(await calls(page, "export_bundle")).toEqual([]);
  await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
  await page.evaluate(() => (window as any).finishResume());
  await expect(primary).toBeEnabled();
  await expect(trigger).toBeEnabled();
  await expect(page.getByRole("status")).toHaveText("Session opened");
});

test("cross-provider continuation shows the pending route", async ({
  page,
}, info) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: unknown) => {
      const result = await original(name, args);
      if (name === "resume_session")
        await new Promise<void>((resolve) => {
          w.finishResume = resolve;
        });
      return result;
    };
  });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await page
    .getByRole("menuitem", { name: /^Continue in Claude Desktop/ })
    .click();
  const pending = page
    .getByRole("status")
    .filter({ hasText: "Context handoff pending" });
  await expect(pending).toContainText("Codex → Claude");
  for (const width of [1160, 900]) {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    await page.screenshot({
      path: info.outputPath(`pending-handoff-${width}.png`),
    });
  }
  await page.evaluate(() => (window as any).finishResume());
  await expect(pending).toHaveCount(0);
});

test("download confirms success only after the ZIP write finishes", async ({
  page,
}) => {
  await detailFixture(page, { savePath: "/test/export/session.zip" });
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: unknown) => {
      const result = await original(name, args);
      if (name === "export_bundle")
        await new Promise<void>((resolve) => {
          w.finishDownload = resolve;
        });
      return result;
    };
  });
  await openSession(page);
  const trigger = page.getByRole("button", {
    name: "Choose how to open session",
  });
  await trigger.click();
  await page
    .getByRole("menuitem", { name: "Download session (.zip)…" })
    .click();
  await expect.poll(() => calls(page, "export_bundle")).toHaveLength(1);
  await expect(trigger).toBeDisabled();
  await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
  await page.evaluate(() => (window as any).finishDownload());
  await expect(page.getByRole("status")).toContainText("Download saved");
  await expect(trigger).toBeEnabled();
  expect(await calls(page, "resume_session")).toEqual([]);
});

test("a failed session download reports the write error without success", async ({
  page,
}) => {
  await detailFixture(page, {
    savePath: "/test/unwritable/session.zip",
    exportError: true,
  });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await page
    .getByRole("menuitem", { name: "Download session (.zip)…" })
    .click();
  await expect(page.getByRole("alert")).toContainText("Couldn’t export ZIP");
  await expect(
    page
      .locator("[data-orka-toast]")
      .getByRole("button", { name: "Try again" }),
  ).toBeVisible();
  await expect(
    page.getByRole("status").filter({ hasText: "Download saved" }),
  ).toHaveCount(0);
  expect(await calls(page, "export_bundle")).toEqual([
    reviewedSessionExport("/test/unwritable/session.zip"),
  ]);
});

test("Warp falls back to a copyable command without claiming the session opened", async ({
  page,
}) => {
  await detailFixture(page, { manualResume: true });
  await page.evaluate(() =>
    Object.defineProperty(navigator, "clipboard", {
      configurable: true,
      value: {
        writeText: async (text: string) => {
          (window as any).copiedResumeCommand = text;
        },
      },
    }),
  );
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await chooseTerminal(page, "Warp");
  await page
    .getByRole("menuitem", {
      name: "Fork in Codex CLI",
      exact: true,
    })
    .click();
  const dialog = page.getByRole("dialog", { name: "Continue in Warp" });
  await expect(
    dialog.getByRole("button", { name: "Close resume command" }),
  ).toBeVisible();
  await expect(
    dialog.getByRole("textbox", { name: "Resume command" }),
  ).toHaveValue(/exact-native-id/);
  await expect(page.locator("[data-orka-toast]")).toHaveCount(0);
  await dialog
    .getByRole("button", { name: "Copy command", exact: true })
    .click();
  expect(
    await page.evaluate(() => (window as any).copiedResumeCommand),
  ).toContain("exact-native-id");
  await dialog.getByRole("button", { name: "Close", exact: true }).click();
  await expect(dialog).toHaveCount(0);
  await page
    .getByRole("button", { name: "Back to Sessions", exact: true })
    .click();
  await openSession(page, "Shared planning");
  await expect(
    page.getByRole("dialog", { name: "Continue in Warp" }),
  ).toHaveCount(0);
});

test("a failed launch gives an error without success or automatic retry", async ({
  page,
}) => {
  await detailFixture(page, { resumeError: true });
  await openSession(page);
  await page
    .getByRole("button", { name: "Fork and open in Codex", exact: true })
    .click();
  await expect(
    page.locator("[data-orka-toast]").getByRole("alert"),
  ).toContainText("Couldn’t open session");
  await expect(page.locator(".detail-info-note--error")).toContainText(
    "Could not launch destination",
  );
  await expect(
    page
      .locator("[data-orka-toast]")
      .getByRole("button", { name: "Try again" }),
  ).toHaveCount(0);
  expect(await calls(page, "resume_session")).toHaveLength(1);
});

test("offline sync does not disable fork and open from cached session history", async ({
  page,
}) => {
  await detailFixture(page, { offline: true });
  await openSession(page);
  const primary = page.getByRole("button", {
    name: "Fork and open in Codex",
    exact: true,
  });
  await expect(primary).toBeEnabled();
  await primary.click();
  await expect
    .poll(() => calls(page, "resume_session"))
    .toEqual([{ id: "session-c", tool: "codex", destination: "desktop" }]);
  await expect(primary).toBeEnabled();
});

test("failed app discovery keeps download available and rechecks when the menu reopens", async ({
  page,
}) => {
  await detailFixture(page, { launchOptions: "error" });
  await openSession(page);
  const trigger = page.getByRole("button", {
    name: "Choose how to open session",
  });
  await trigger.click();
  const menu = page.getByRole("menu", { name: "Open session" });
  await expect(
    menu.getByRole("menuitem", { name: "Download session (.zip)…" }),
  ).toBeEnabled();
  const before = (await calls(page, "session_launch_options")).length;
  await page.keyboard.press("Escape");
  await trigger.click();
  await expect
    .poll(async () => (await calls(page, "session_launch_options")).length)
    .toBeGreaterThan(before);
  await expect(menu).toBeVisible();
});

test("failed app discovery offers an accessible retry and recovers", async ({
  page,
}) => {
  await detailFixture(page, { launchOptions: "error" });
  await openSession(page);
  const trigger = page.getByRole("button", {
    name: "Choose how to open session",
  });
  await trigger.click();
  const menu = page.getByRole("menu", { name: "Open session" });
  await expect(
    menu.getByRole("menuitem", { name: "Download session (.zip)…" }),
  ).toBeEnabled();
  await expect(menu.getByRole("alert")).toContainText(
    "Couldn’t check compatible apps",
  );
  const retry = menu.getByRole("menuitem", { name: "Retry checking apps" });
  await expect(retry).toBeVisible();
  const before = (await calls(page, "session_launch_options")).length;
  await page.evaluate(() => {
    (window as any).launchRecovered = true;
    (window as any).deferLaunchRecovery = true;
  });
  await page.keyboard.press("Home");
  await expect(retry).toBeFocused();
  await page.keyboard.press("Enter");
  await expect
    .poll(async () => (await calls(page, "session_launch_options")).length)
    .toBe(before + 1);
  await expect(menu.getByRole("status")).toHaveText(
    "Checking compatible apps…",
  );
  await expect(retry).toBeFocused();
  await expect(retry).toBeDisabled();
  await page.keyboard.press("Enter");
  expect((await calls(page, "session_launch_options")).length).toBe(before + 1);
  await page.evaluate(() => (window as any).finishLaunchOptions());
  await expect(menu).toBeVisible();
  await expect(menu.getByRole("alert")).toHaveCount(0);
  const recovered = menu.getByRole("menuitem", {
    name: "Fork in Codex Default",
  });
  await expect(recovered).toBeEnabled();
  await expect(recovered).toBeFocused();
});

test("failed app discovery returns focus to the trigger when recovery has no actions", async ({
  page,
}) => {
  await detailFixture(page, {
    launchOptions: "error",
    noApps: true,
    deletedCandidate: true,
  });
  await openSession(page);
  await page.getByRole("button", { name: "View incoming version" }).click();
  const trigger = page.getByRole("button", {
    name: "Choose how to open session",
  });
  await trigger.click();
  const menu = page.getByRole("menu", { name: "Open session" });
  await expect(menu.getByRole("alert")).toContainText(
    "Couldn’t check compatible apps",
  );
  const retry = menu.getByRole("menuitem", { name: "Retry checking apps" });
  await page.evaluate(() => ((window as any).launchRecovered = true));
  await page.keyboard.press("Home");
  await expect(retry).toBeFocused();
  await page.keyboard.press("Enter");
  await expect(menu.getByText("No compatible app available.")).toBeVisible();
  await expect(menu.getByRole("menuitem")).toHaveCount(0);
  await expect(trigger).toBeFocused();
});

test("late launch options cannot enable a different session", async ({
  page,
}) => {
  await detailFixture(page, { launchOptions: "slow" });
  await openSession(page);
  await expect
    .poll(() => calls(page, "session_launch_options"))
    .toHaveLength(1);
  await page
    .getByRole("button", { name: "Back to Sessions", exact: true })
    .click();
  await page.evaluate(() => (window as any).finishLaunchOptions());
  await openSession(page, "Shared planning");
  await expect(
    page.getByRole("button", {
      name: "Fork and open in Claude Desktop",
      exact: true,
    }),
  ).toBeDisabled();
  await expect
    .poll(() => calls(page, "session_launch_options"))
    .toHaveLength(2);
  await page.evaluate(() => (window as any).finishLaunchOptions());
  await expect(
    page.getByRole("button", {
      name: "Fork and open in Claude Desktop",
      exact: true,
    }),
  ).toBeEnabled();
});

for (const dimension of ["profile", "user", "service"] as const) {
  for (const pendingOptions of [true, false]) {
    test(`session ${pendingOptions ? "launch options" : "manual command"} cannot leak across ${dimension} changes`, async ({
      page,
    }) => {
      await page.clock.install();
      await detailFixture(page, { manualResume: !pendingOptions });
      await page.evaluate(
        ({ dimension, pendingOptions }) => {
          const w = window as any;
          const original = w.__TAURI_INTERNALS__.invoke;
          w.changedScope = false;
          w.pendingLaunchOptions = [];
          w.__TAURI_INTERNALS__.invoke = async (
            name: string,
            args: unknown,
          ) => {
            const result = await original(name, args);
            if (name === "snapshot" && w.changedScope) {
              if (dimension === "profile")
                return { ...result, profile: "another-profile" };
              if (dimension === "user")
                return { ...result, user: "another-user" };
              return {
                ...result,
                config: {
                  ...result.config,
                  apiUrl: "https://another-service.example",
                },
              };
            }
            if (name === "session_launch_options" && pendingOptions)
              return new Promise((resolve) => {
                w.pendingLaunchOptions.push(() => resolve(result));
              });
            return result;
          };
        },
        { dimension, pendingOptions },
      );
      await openSession(page);
      if (!pendingOptions) {
        await page
          .getByRole("button", { name: "Choose how to open session" })
          .click();
        await chooseTerminal(page, "Warp");
        await page
          .getByRole("menuitem", {
            name: "Fork in Codex CLI",
            exact: true,
          })
          .click();
        await expect(
          page.getByRole("dialog", { name: "Continue in Warp" }),
        ).toBeVisible();
      } else {
        await expect
          .poll(() => calls(page, "session_launch_options"))
          .toHaveLength(1);
      }
      await page.evaluate(() => {
        (window as any).changedScope = true;
      });
      await page.clock.runFor(3100);
      await expect(
        page.getByRole("dialog", { name: "Continue in Warp" }),
      ).toHaveCount(0);
      const primary = page.getByRole("button", {
        name: "Fork and open in Codex",
        exact: true,
      });
      if (pendingOptions) {
        await expect
          .poll(() => calls(page, "session_launch_options"))
          .toHaveLength(2);
        await page.evaluate(() => (window as any).pendingLaunchOptions[0]());
        await page.clock.runFor(32);
        await expect(primary).toBeDisabled();
        await page.evaluate(() => (window as any).pendingLaunchOptions[1]());
      }
      await expect(primary).toBeEnabled();
      expect(await calls(page, "resume_session")).toHaveLength(
        pendingOptions ? 0 : 1,
      );
    });
  }
}

for (const [tool, sourceTitle, label] of [
  ["codex", "Polish navigation", "Codex"],
  ["claude", "Shared planning", "Claude Desktop"],
] as const) {
  for (const width of [1160, 900]) {
    test(`${tool} session launcher keyboard access, layout, and reduced motion at ${width}px`, async ({
      page,
    }) => {
      await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
      await page.emulateMedia({ reducedMotion: "reduce" });
      const title =
        width === 900
          ? "Implement a provider-agnostic session launcher and preserve teammate continuation behavior"
          : "Polish navigation";
      await detailFixture(page, { sessionTitle: title });
      await openSession(page, tool === "codex" ? title : sourceTitle);
      await expect(
        page.getByRole("button", {
          name: `Fork and open in ${label}`,
          exact: true,
        }),
      ).toHaveText(`Fork and open in ${label}`);
      const heading = page.locator(".detail-title-card");
      expect((await heading.boundingBox())!.width).toBeGreaterThanOrEqual(280);
      const trigger = page.getByRole("button", {
        name: "Choose how to open session",
      });
      await trigger.focus();
      await page.keyboard.press("Enter");
      const menu = page.getByRole("menu", { name: "Open session" });
      await expect(menu).toBeVisible();
      await page.keyboard.press("End");
      await expect(
        page.getByRole("menuitem", { name: "Download session (.zip)…" }),
      ).toBeFocused();
      await page.keyboard.press("Home");
      await expect(
        page.getByRole("menuitem", {
          name: `Fork in ${label} Default`,
          exact: true,
        }),
      ).toBeFocused();
      await page.keyboard.press("ArrowDown");
      await expect(
        page.getByRole("menuitem", {
          name: new RegExp(
            `^Fork in ${tool === "claude" ? "Claude Code CLI" : "Codex CLI"}`,
          ),
        }),
      ).toBeFocused();
      const bounds = await menu.boundingBox();
      expect(bounds!.x).toBeGreaterThanOrEqual(0);
      expect(bounds!.x + bounds!.width).toBeLessThanOrEqual(width);
      expect(bounds!.y + bounds!.height).toBeLessThanOrEqual(
        width === 900 ? 640 : 800,
      );
      const accessibility = await new AxeBuilder({ page })
        .include('[role="menu"]')
        .analyze();
      expect(accessibility.violations).toEqual([]);
      await page.screenshot({
        path: `artifacts/session-launcher-${tool}-${width}.png`,
      });
      await page.keyboard.press("Escape");
      await expect(trigger).toBeFocused();
    });
  }
}

async function readerContent(page: Page, content: string) {
  await page.evaluate((content) => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      const value = await original(name, args);
      if (name === "inspect_resource" && args.id === "memory-a")
        return { ...value, content };
      if (name === "session_messages")
        return {
          ...value,
          total: 1,
          messages: [{ index: 0, role: "assistant", text: content }],
        };
      return value;
    };
  }, content);
}

async function openMemory(page: Page) {
  await page.getByRole("button", { name: /^Memories/ }).click();
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
}

for (const width of [1160, 900])
  test(`Mermaid renders in the existing reader at ${width}px and preserves source and diffs`, async ({
    page,
  }) => {
    await page.setViewportSize({ width, height: width === 900 ? 640 : 800 });
    const diagramRequests: string[] = [];
    page.on("request", (request) => {
      if (/node_modules.*mermaid|\/mermaid[^/]*\.js/.test(request.url()))
        diagramRequests.push(request.url());
    });
    await page.route("**/", async (route) => {
      if (route.request().resourceType() !== "document")
        return route.continue();
      const response = await route.fetch();
      await route.fulfill({
        response,
        headers: {
          ...response.headers(),
          "content-security-policy":
            "default-src 'self'; connect-src ipc: http://ipc.localhost; style-src 'self' 'unsafe-inline'; img-src 'self' data:; script-src 'self'",
        },
      });
    });
    await detailFixture(page);
    await expect(page.getByRole("button", { name: /^Memories/ })).toBeVisible();
    expect(diagramRequests).toEqual([]);
    const source =
      "# Architecture\n\n```mermaid\nflowchart LR\n  A[Shared context] --> B[Native tools]\n```\n\n```js\nconst unchanged = true;\n```";
    await readerContent(page, source);
    await openMemory(page);
    const diagram = page.getByRole("img", { name: "Mermaid diagram" });
    await expect(diagram.locator("svg")).toBeVisible();
    await expect(diagram).toContainText("Shared context");
    await expect(page.locator("pre code.language-js")).toHaveText(
      "const unchanged = true;\n",
    );
    expect(diagramRequests.length).toBeGreaterThan(0);
    expect(
      await page.evaluate(
        () => document.documentElement.scrollWidth <= innerWidth,
      ),
    ).toBe(true);
    await expect(page.locator(".mermaid-measure")).toHaveCount(0);
    await page.screenshot({
      path: test.info().outputPath(`mermaid-${width}.png`),
    });
    const axe = await new AxeBuilder({ page })
      .include(".resource-detail")
      .analyze();
    expect(axe.violations).toEqual([]);
    await more(page).click();
    await page
      .getByRole("menuitem", { name: "Show Markdown", exact: true })
      .click();
    await expect(diagram).toHaveCount(0);
    await expect(
      page.getByRole("group", { name: "Markdown source" }),
    ).toContainText("flowchart LR");
    await page
      .getByRole("button", { name: "More resource actions", exact: true })
      .click();
    await page
      .getByRole("menuitem", { name: "Compare with previous revision" })
      .click();
    await expect(page.locator(".diff-card")).toContainText("flowchart LR");
    await expect(diagram).toHaveCount(0);
  });

test("session conversations render Mermaid while transcripts stay literal and lazy", async ({
  page,
}) => {
  await detailFixture(page);
  await readerContent(
    page,
    "```mermaid\nsequenceDiagram\n  User->>Orka: Read shared context\n```",
  );
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  await expect(
    page.locator(".session-turn .mermaid-diagram svg"),
  ).toBeVisible();
  expect(await calls(page, "open_transcript")).toEqual([]);
  await page.getByRole("button", { name: "Transcript", exact: true }).click();
  await expect(page.locator(".session-view pre.content")).toHaveText([
    /Some content/,
  ]);
  await expect(page.locator(".mermaid-diagram")).toHaveCount(0);
});

test("an oversized transcript offers the selected snapshot download", async ({
  page,
}) => {
  await detailFixture(page, { savePath: "/test/export/session.zip" });
  await page.evaluate(() => {
    const bridge = (window as any).__TAURI_INTERNALS__;
    const invoke = bridge.invoke;
    bridge.invoke = async (command: string, args: unknown) => {
      if (command === "read_transcript") throw "transcript_preview_too_large";
      return invoke(command, args);
    };
  });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  await page.getByRole("button", { name: "Transcript", exact: true }).click();
  const view = page.locator(".session-view");
  await expect(
    view.getByText("Transcript exceeds the preview limit"),
  ).toBeVisible();
  await view.getByRole("button", { name: "View incoming version" }).click();
  const state = view
    .getByRole("status")
    .filter({ hasText: "Transcript exceeds the preview limit" });
  await expect(state.getByRole("button", { name: "Retry" })).toHaveCount(0);
  await state
    .getByRole("button", { name: "Download incoming version" })
    .click();
  await expect
    .poll(() => calls(page, "export_bundle"))
    .toEqual([
      {
        id: "session-c",
        path: "/test/export/session.zip",
        sessionSnapshot: {
          conflictId: "conflict-1",
          snapshotHash: "incoming-snapshot",
        },
      },
    ]);
});

test("a large transcript streams ranges and downloads the selected snapshot", async ({
  page,
}) => {
  await detailFixture(page, {
    savePath: "/test/export/session.zip",
    sessionLineageFirst: true,
  });
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      const value = await original(name, args);
      if (name === "read_transcript") {
        const total = 44_500_000;
        const end = args.offset ?? total;
        const offset =
          args.offset === null || args.before
            ? Math.max(0, end - args.maxBytes)
            : args.offset;
        const nextOffset =
          args.offset === null || args.before
            ? end
            : Math.min(total, offset + args.maxBytes);
        const prefix = offset === 0 ? "Start of large transcript\n" : "";
        const suffix = nextOffset === total ? "\nEnd of large transcript" : "";
        const body = "Trace line from the large synthetic transcript.\n";
        const size = nextOffset - offset - prefix.length - suffix.length;
        const text =
          prefix +
          body.repeat(Math.ceil(size / body.length)).slice(0, size) +
          suffix;
        return { offset, text, nextOffset, eof: nextOffset === total };
      }
      return value;
    };
  });
  await page.getByRole("button", { name: /^Sessions/ }).click();
  await page
    .getByRole("button", { name: "Polish navigation", exact: true })
    .click();
  await page.getByRole("button", { name: "Transcript", exact: true }).click();
  const view = page.locator(".session-view");
  await expect(view).toContainText("Start of large transcript");
  expect(
    (await calls(page, "inspect_resource")).filter(
      (entry: any) => entry.id === "session-c",
    ),
  ).toEqual([]);
  expect(await calls(page, "open_transcript")).toEqual([
    { id: "session-c", conflictId: null },
  ]);
  const reads = await calls(page, "read_transcript");
  expect(reads[0]).toMatchObject({ offset: 0 });
  expect(reads.every((read: any) => read.maxBytes <= 32 * 1024)).toBe(true);
  await view.getByRole("button", { name: "Jump to end", exact: true }).click();
  await expect(view).toContainText("End of large transcript");
  await view
    .getByRole("button", { name: "Download session", exact: true })
    .first()
    .click();
  const download = { id: "session-c", path: "/test/export/session.zip" };
  const sharedDownload = {
    ...download,
    sessionSnapshot: { snapshotHash: "shared-snapshot" },
  };
  await expect
    .poll(() => calls(page, "export_bundle"))
    .toEqual([sharedDownload]);
  await page.getByRole("button", { name: "View incoming version" }).click();
  await view
    .getByRole("button", { name: "Download incoming version", exact: true })
    .click();
  await expect
    .poll(() => calls(page, "export_bundle"))
    .toEqual([
      sharedDownload,
      {
        ...download,
        sessionSnapshot: {
          conflictId: "conflict-1",
          snapshotHash: "incoming-snapshot",
        },
      },
    ]);
  const axe = await new AxeBuilder({ page })
    .include(".resource-detail")
    .analyze();
  expect(axe.violations).toEqual([]);
});

test("scrolling forward reaches the exact last line without jumping", async ({
  page,
}) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    const transcript =
      "First visible record\n" +
      Array.from(
        { length: 3500 },
        (_, i) => `Record ${i} has synthetic text.\n`,
      ).join("") +
      "Exact final record";
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      const value = await original(name, args);
      if (name !== "read_transcript") return value;
      const nextOffset = Math.min(
        transcript.length,
        args.offset + args.maxBytes,
      );
      await new Promise((resolve) => setTimeout(resolve, 35));
      return {
        offset: args.offset,
        nextOffset,
        text: transcript.slice(args.offset, nextOffset),
        eof: nextOffset === transcript.length,
      };
    };
  });
  await openSession(page);
  await page.getByRole("button", { name: "Transcript", exact: true }).click();
  const region = page.getByRole("region", { name: "Transcript text" });
  const reader = page.locator(".detail-reader");
  await expect(region).toContainText("First visible record");
  await expect
    .poll(
      async () => {
        await reader.evaluate((element) => {
          element.scrollTop = element.scrollHeight;
        });
        return (await region.textContent())?.includes("Exact final record");
      },
      { intervals: [60], timeout: 12000 },
    )
    .toBe(true);
  const reads = await calls(page, "read_transcript");
  expect(reads.length).toBeGreaterThan(4);
  expect(
    reads.every((read: any) => Number.isInteger(read.offset) && !read.before),
  ).toBe(true);
  await expect(region).not.toContainText("First visible record");
  expect(
    await region.locator(".transcript-block[data-offset]").count(),
  ).toBeLessThan(12);
});

test("leaving Transcript closes its reader and ignores a late page", async ({
  page,
}) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    let opened = 0;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      const value = await original(name, args);
      if (name === "open_transcript")
        return { ...value, readerId: `reader-${++opened}` };
      if (name === "read_transcript") {
        const old = args.readerId === "reader-1";
        if (old)
          await new Promise<void>((resolve) => {
            w.finishOldTranscript = resolve;
          });
        const text = old ? "Stale transcript page" : "New transcript page";
        return { offset: 0, text, nextOffset: text.length, eof: true };
      }
      return value;
    };
  });
  await openSession(page);
  const transcript = page.getByRole("button", {
    name: "Transcript",
    exact: true,
  });
  await transcript.click();
  await expect
    .poll(() => page.evaluate(() => typeof (window as any).finishOldTranscript))
    .toBe("function");
  await page.getByRole("button", { name: "Conversation", exact: true }).click();
  await expect(
    page.getByText("Session conversation", { exact: true }),
  ).toBeVisible();
  await expect
    .poll(() => calls(page, "close_transcript"))
    .toEqual([{ readerId: "reader-1" }]);
  await transcript.click();
  await expect(
    page.getByText("New transcript page", { exact: true }),
  ).toBeVisible();
  await page.evaluate(() => (window as any).finishOldTranscript());
  await expect(
    page.getByText("New transcript page", { exact: true }),
  ).toBeVisible();
  await expect(
    page.getByText("Stale transcript page", { exact: true }),
  ).toHaveCount(0);
});

test("reopening the transcript refreshes a stale download version", async ({
  page,
}) => {
  await detailFixture(page, { savePath: "/test/export/session.zip" });
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    let snapshotHash = "first-snapshot";
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      const value = await original(name, args);
      if (name === "open_transcript" && args.id === "session-c")
        return {
          readerId: snapshotHash,
          sessionSnapshot: { snapshotHash },
        };
      if (name === "read_transcript") {
        const text =
          args.readerId === "first-snapshot"
            ? "Original snapshot text"
            : "Refreshed snapshot text";
        return { offset: 0, text, nextOffset: text.length, eof: true };
      }
      if (
        name === "export_bundle" &&
        args.sessionSnapshot?.snapshotHash === "first-snapshot"
      ) {
        snapshotHash = "new-snapshot";
        throw "session_snapshot_changed";
      }
      return value;
    };
  });
  await openSession(page);
  const transcript = page.getByRole("button", {
    name: "Transcript",
    exact: true,
  });
  await transcript.click();
  const state = page.locator(".session-view");
  const download = state
    .getByRole("button", {
      name: "Download session",
      exact: true,
    })
    .first();
  await expect(state).toContainText("Original snapshot text");
  await download.click();
  const error = page.locator("[data-orka-toast]");
  await expect(error.getByRole("alert")).toHaveText(
    "Session changed. Reopen the transcript to download.",
  );
  await expect(error.getByRole("button", { name: "Try again" })).toHaveCount(0);
  await error.getByRole("button", { name: "Dismiss" }).click();

  await page.getByRole("button", { name: "Conversation", exact: true }).click();
  await transcript.click();
  await expect(state).toContainText("Refreshed snapshot text");
  await download.click();
  await expect(
    page.getByRole("status").filter({ hasText: "Download saved" }),
  ).toBeVisible();
  expect(await calls(page, "export_bundle")).toEqual([
    {
      id: "session-c",
      path: "/test/export/session.zip",
      sessionSnapshot: { snapshotHash: "first-snapshot" },
    },
    {
      id: "session-c",
      path: "/test/export/session.zip",
      sessionSnapshot: { snapshotHash: "new-snapshot" },
    },
  ]);
});

test("invalid Mermaid retains readable source without leaving error DOM behind", async ({
  page,
}) => {
  await detailFixture(page);
  const source = "flowchart LR\n  A[broken";
  await readerContent(page, ["```mermaid", source, "```"].join("\n"));
  await openMemory(page);
  await expect(page.locator(".mermaid-status")).toHaveText(
    "Diagram unavailable. Showing source.",
  );
  const reader = page.getByRole("article", { name: "Rendered Markdown" });
  await expect(
    reader.getByRole("group", { name: "Mermaid code" }),
  ).toContainText("A[broken");
  await reader.getByRole("button", { name: "Copy code" }).press("Enter");
  await expect(reader.getByText("Code copied", { exact: true })).toBeVisible();
  expect(await page.evaluate(() => (window as any).copiedText)).toBe(source);
  await expect(
    page.locator(".mermaid-diagram, .mermaid-measure, body > svg"),
  ).toHaveCount(0);
  await expect(
    page.getByRole("button", { name: "Open in editor", exact: true }),
  ).toBeEnabled();
});

test("synced Mermaid cannot enable HTML or interactive links through directives", async ({
  page,
}) => {
  await detailFixture(page);
  await readerContent(
    page,
    '```mermaid\n%%{init: {"securityLevel": "loose", "flowchart": {"htmlLabels": true}}}%%\nflowchart LR\n  A[Shared context] --> B[Native tools]\n  click A "https://example.com"\n```',
  );
  await openMemory(page);
  await expect(page.locator(".mermaid-diagram svg")).toBeVisible();
  await expect(
    page.locator(
      ".mermaid-diagram a, .mermaid-diagram foreignObject, .mermaid-diagram script",
    ),
  ).toHaveCount(0);
});

test("Mermaid diagram nodes keep the invisible utility class", async ({
  page,
}) => {
  await detailFixture(page);
  await readerContent(
    page,
    [
      "```mermaid",
      "flowchart LR",
      "  A[Spacer] --> B[Visible node]",
      "  class A invisible",
      "```",
    ].join("\n"),
  );
  await openMemory(page);
  const diagram = page.getByRole("img", { name: "Mermaid diagram" });
  await expect(diagram.locator("svg")).toBeVisible();
  await expect(diagram.locator("g.node.invisible")).toHaveCSS(
    "visibility",
    "hidden",
  );
  await expect(diagram.locator("g.node:not(.invisible)")).toBeVisible();
});

test("resource reads work offline and reuse the current revision on return", async ({
  page,
  context,
}) => {
  await detailFixture(page);
  await openMemory(page);
  await expect(page.locator(".resource-detail")).toContainText("Some content");
  await page
    .getByRole("button", { name: "Back to Memories", exact: true })
    .click();
  await context.setOffline(true);
  await page
    .getByRole("button", { name: "Architecture notes", exact: true })
    .click();
  await expect(page.locator(".resource-detail h2").first()).toHaveText(
    "Architecture notes",
  );
  await page
    .getByRole("button", { name: "Back to Memories", exact: true })
    .click();
  await page
    .getByRole("button", { name: "Design decisions", exact: true })
    .click();
  await expect(page.locator(".resource-detail")).toContainText("Some content");
  expect(
    (await calls(page, "inspect_resource")).filter(
      (args: any) => args.id === "memory-a",
    ),
  ).toHaveLength(1);
});

test("a new revision refreshes the open resource instead of serving the cached version", async ({
  page,
}) => {
  await page.clock.install();
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.readerRevision = 1;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
      const value = await original(name, args);
      if (name === "snapshot")
        return {
          ...value,
          resources: value.resources.map((r: any) =>
            r.resourceId === "memory-a"
              ? { ...r, revision: w.readerRevision }
              : r,
          ),
        };
      if (name === "inspect_resource" && args.id === "memory-a")
        return { ...value, content: `Version ${w.readerRevision}` };
      return value;
    };
  });
  await openMemory(page);
  await expect(
    page.getByRole("article", { name: "Rendered Markdown" }),
  ).toHaveText(["Version 1"]);
  await page.evaluate(() => {
    (window as any).readerRevision = 2;
  });
  await page.clock.runFor(3100);
  await expect(
    page.getByRole("article", { name: "Rendered Markdown" }),
  ).toHaveText(["Version 2"]);
});

for (const dimension of ["profile", "user", "service"])
  test(`resource caches are cleared across ${dimension} changes`, async ({
    page,
  }) => {
    await page.clock.install();
    await detailFixture(page);
    await page.evaluate((dimension) => {
      const w = window as any;
      const original = w.__TAURI_INTERNALS__.invoke;
      w.changedScope = false;
      w.scopedReads = 0;
      w.__TAURI_INTERNALS__.invoke = async (name: string, args: any) => {
        const value = await original(name, args);
        if (name === "snapshot" && w.changedScope) {
          if (dimension === "profile")
            return { ...value, profile: "another-profile" };
          if (dimension === "user") return { ...value, user: "another-user" };
          return {
            ...value,
            config: {
              ...value.config,
              apiUrl: "https://another-service.local",
            },
          };
        }
        if (name === "inspect_resource" && args.id === "memory-a")
          return { ...value, content: `Scoped read ${++w.scopedReads}` };
        return value;
      };
    }, dimension);
    await openMemory(page);
    await expect(
      page.getByRole("article", { name: "Rendered Markdown" }),
    ).toHaveText(["Scoped read 1"]);
    await page.evaluate(() => {
      (window as any).changedScope = true;
    });
    await page.clock.runFor(3100);
    await expect(
      page.getByRole("article", { name: "Rendered Markdown" }),
    ).toHaveText(["Scoped read 2"]);
    await page.evaluate(() => {
      (window as any).changedScope = false;
    });
    await page.clock.runFor(3100);
    await expect(
      page.getByRole("article", { name: "Rendered Markdown" }),
    ).toHaveText(["Scoped read 3"]);
  });

test("reduced motion keeps navigation aligned and Settings keyboard focus intact", async ({
  page,
}) => {
  await page.emulateMedia({ reducedMotion: "reduce" });
  await detailFixture(page);
  const memories = page.getByRole("button", { name: /^Memories/ });
  await memories.focus();
  await page.keyboard.press("Enter");
  const highlight = page.locator(".project-section-highlight");
  await expect
    .poll(async () => {
      const [marker, row] = await Promise.all([
        highlight.boundingBox(),
        memories.boundingBox(),
      ]);
      return Math.abs(marker!.y - row!.y);
    })
    .toBeLessThan(1);
  const settings = page.getByRole("button", { name: "Settings", exact: true });
  await settings.focus();
  await page.keyboard.press("Enter");
  const dialog = page.getByRole("region", { name: "Settings", exact: true });
  await expect(dialog).toBeVisible();
  await expect(dialog).toHaveCSS("opacity", "1");
  expect(
    await dialog.evaluate(
      (element) =>
        element
          .getAnimations()
          .filter((animation) => animation.playState === "running").length,
    ),
  ).toBe(0);
  await page.keyboard.press("Escape");
  await expect(dialog).toHaveCount(0);
  await expect(settings).toBeFocused();
});

for (const [title, label, tool] of [
  ["Polish navigation", "Codex CLI", "codex"],
  ["Shared planning", "Claude Code CLI", "claude"],
] as const) {
  test(`CLI-origin ${tool} sessions default to their original CLI`, async ({
    page,
  }) => {
    await detailFixture(page, { cliOrigin: true });
    await openSession(page, title);
    await page
      .getByRole("button", { name: `Fork and open in ${label}`, exact: true })
      .click();
    expect((await calls(page, "resume_session")).at(-1)).toEqual({
      id: tool === "codex" ? "session-c" : "session-m",
      tool,
      destination: "terminal",
    });
    await page
      .getByRole("button", { name: "Choose how to open session" })
      .click();
    await expect(page.getByRole("menuitem").first()).toContainText(
      `Fork in ${label}Default`,
    );
  });
}

test("cross-provider CLI continuation names immediate startup and uses the selected terminal", async ({
  page,
}) => {
  await detailFixture(page);
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await chooseTerminal(page, "Warp");
  const cli = page.getByRole("menuitem", {
    name: /^Continue in Claude Code CLI/,
  });
  await expect(cli).toHaveAccessibleDescription(
    "Starts a new conversation in Warp with this session’s context",
  );
  await cli.click();
  expect((await calls(page, "resume_session")).at(-1)).toEqual({
    id: "session-c",
    tool: "claude",
    destination: "warp",
  });
});

test("copy session prompt works without apps or a connected folder and confirms inline", async ({
  page,
}) => {
  await detailFixture(page, { noApps: true, disconnected: true });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  const copy = page.getByRole("menuitem", {
    name: /Copy session prompt/,
  });
  const before = await copy.evaluate((element) => element.clientWidth);
  await copy.click();
  await expect(copy).toHaveAttribute("data-copied", "true");
  expect(await page.evaluate(() => (window as any).copiedText)).toContain(
    "Original request",
  );
  expect(await page.evaluate(() => (window as any).copiedText)).toContain(
    "Complete answer",
  );
  await expect(page.getByRole("menu", { name: "Open session" })).toBeVisible();
  expect(await copy.evaluate((element) => element.clientWidth)).toBe(before);
  expect(
    (await new AxeBuilder({ page }).include('[role="menu"]').analyze())
      .violations,
  ).toEqual([]);
  expect(await calls(page, "resume_session")).toEqual([]);
});

test("each conflict reader menu copies the displayed session version", async ({
  page,
}) => {
  await detailFixture(page);
  await openSession(page);
  const copy = page.getByRole("menuitem", {
    name: "Copy session prompt",
    exact: true,
  });
  await page.getByRole("button", { name: "More resource actions" }).click();
  await copy.click();
  await expect
    .poll(() => calls(page, "session_handoff_prompt"))
    .toEqual([reviewedSession()]);

  await page.getByRole("button", { name: "View incoming version" }).click();
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await copy.click();
  await expect
    .poll(() => calls(page, "session_handoff_prompt"))
    .toHaveLength(2);
  await page.keyboard.press("Escape");

  await page.getByRole("button", { name: "More resource actions" }).click();
  await page
    .getByRole("menuitem", { name: "Continue or fork in…", exact: true })
    .click();
  const launcher = page.getByRole("dialog", {
    name: "Continue or fork session",
  });
  await launcher
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await copy.click();
  await expect
    .poll(() => calls(page, "session_handoff_prompt"))
    .toEqual([
      reviewedSession(),
      reviewedSession("conflict-1"),
      reviewedSession("conflict-1"),
    ]);
});

test("changing the displayed conflict side cancels a pending clipboard write", async ({
  page,
}) => {
  await detailFixture(page);
  await openSession(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: unknown) => {
      const result = await original(name, args);
      if (name === "session_handoff_prompt")
        await new Promise<void>((resolve) => {
          w.finishPrompt = resolve;
        });
      return result;
    };
  });
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await page
    .getByRole("menuitem", { name: "Copy session prompt", exact: true })
    .click();
  await expect
    .poll(() => calls(page, "session_handoff_prompt"))
    .toHaveLength(1);
  await page.keyboard.press("Escape");
  await page.getByRole("button", { name: "View incoming version" }).click();
  await page.evaluate(() => (window as any).finishPrompt());
  await expect(
    page.getByRole("button", { name: "View incoming version" }),
  ).toHaveAttribute("aria-pressed", "true");
  expect(await page.evaluate(() => (window as any).copiedText)).toBeUndefined();
});

for (const failure of ["history", "clipboard"] as const) {
  test(`copy session prompt reports ${failure} failure without copied feedback`, async ({
    page,
  }) => {
    await detailFixture(page, { promptError: failure === "history" });
    if (failure === "clipboard")
      await page.evaluate(() =>
        Object.defineProperty(navigator, "clipboard", {
          configurable: true,
          value: {
            writeText: async () => {
              throw new Error("Clipboard denied");
            },
          },
        }),
      );
    await openSession(page);
    await page
      .getByRole("button", { name: "Choose how to open session" })
      .click();
    const copy = page.getByRole("menuitem", {
      name: "Copy session prompt",
      exact: true,
    });
    await copy.click();
    await expect(copy).toHaveAttribute("data-copied", "false");
    await expect(page.locator(".session-launcher-copy-error")).toContainText(
      "Couldn’t copy session prompt",
    );
  });
}

test("a late prompt cannot copy context after selecting another session", async ({
  page,
}) => {
  await detailFixture(page);
  await page.evaluate(() => {
    const w = window as any;
    const original = w.__TAURI_INTERNALS__.invoke;
    w.__TAURI_INTERNALS__.invoke = async (name: string, args: unknown) => {
      const result = await original(name, args);
      if (name === "session_handoff_prompt")
        await new Promise<void>((resolve) => {
          w.finishPrompt = resolve;
        });
      return result;
    };
  });
  await openSession(page);
  await page
    .getByRole("button", { name: "Choose how to open session" })
    .click();
  await page
    .getByRole("menuitem", { name: "Copy session prompt", exact: true })
    .click();
  await expect
    .poll(() => calls(page, "session_handoff_prompt"))
    .toHaveLength(1);
  await page.keyboard.press("Escape");
  await page
    .getByRole("button", { name: "Back to Sessions", exact: true })
    .click();
  await openSession(page, "Shared planning");
  await page.evaluate(() => (window as any).finishPrompt());
  await expect(
    page.getByRole("button", {
      name: "Fork and open in Claude Desktop",
      exact: true,
    }),
  ).toBeEnabled();
  expect(await page.evaluate(() => (window as any).copiedText)).toBeUndefined();
});

test("hands off the reviewed incoming version from the detail menu and session launcher", async ({
  page,
}) => {
  await detailFixture(page, {
    browserHandoffs: "conflict",
    holdIncomingConversation: true,
  });
  await openSession(page);
  await page.getByRole("button", { name: "View incoming version" }).click();
  await expect
    .poll(() => calls(page, "session_messages"))
    .toContainEqual(
      expect.objectContaining({ id: "session-c", conflictId: "conflict-1" }),
    );
  await page
    .getByRole("button", { name: "Choose how to open session", exact: true })
    .click();
  await expect(
    page.getByRole("menu", { name: "Open session", exact: true }),
  ).toBeVisible();
  await expect(
    page.getByRole("menuitem", { name: "Share handoff link…", exact: true }),
  ).toHaveCount(0);
  await page.keyboard.press("Escape");
  await page.evaluate(() =>
    (
      window as unknown as { finishIncomingRead: () => void }
    ).finishIncomingRead(),
  );
  await expect(
    page.getByText("Incoming conversation", { exact: true }),
  ).toBeVisible();
  for (const trigger of [
    "More resource actions",
    "Choose how to open session",
  ]) {
    await page.getByRole("button", { name: trigger, exact: true }).click();
    if (trigger === "More resource actions")
      await page
        .getByRole("menuitem", { name: "More actions", exact: true })
        .press("ArrowRight");
    await page
      .getByRole("menuitem", { name: "Share handoff link…", exact: true })
      .click();
    const dialog = page.getByRole("dialog", { name: "Share handoff link" });
    await dialog.getByRole("button", { name: "Create handoff link" }).click();
    await expect(dialog.getByRole("alert")).toContainText(
      "Test stopped after recording the request.",
    );
    await dialog.getByRole("button", { name: "Cancel" }).click();
  }
  const selection = expect.objectContaining({
    sessionId: "session-c",
    sessionSnapshot: {
      conflictId: "conflict-1",
      snapshotHash: "incoming-content",
    },
  });
  expect(await calls(page, "handoff_candidates")).toEqual([
    selection,
    selection,
  ]);
  const create = {
    input: expect.objectContaining({
      sessionId: "session-c",
      sessionSnapshot: {
        conflictId: "conflict-1",
        snapshotHash: "incoming-content",
        title: "Incoming session",
      },
    }),
  };
  expect(await calls(page, "create_handoff")).toEqual([create, create]);
});

test("a changed live conversation or full transcript must be reviewed before sharing", async ({
  page,
}) => {
  await detailFixture(page, { browserHandoffs: "live" });
  await openSession(page);
  const dialog = page.getByRole("dialog", { name: "Share handoff link" });
  for (const mode of ["Conversation", "Transcript"]) {
    if (mode === "Transcript")
      await page
        .getByRole("button", { name: "Transcript", exact: true })
        .click();
    await page
      .getByRole("button", { name: "Choose how to open session" })
      .click();
    await page
      .getByRole("menuitem", { name: "Share handoff link…", exact: true })
      .click();
    await expect(dialog.getByRole("alert")).toContainText(
      "Reopen the session to review it",
    );
    await expect(
      dialog.getByRole("button", { name: "Create handoff link" }),
    ).toHaveCount(0);
    await dialog
      .getByRole("button", { name: "Close", exact: true })
      .last()
      .click();
  }
  expect(await calls(page, "handoff_candidates")).toEqual(
    ["conversation-version", "shared-snapshot"].map((snapshotHash) =>
      expect.objectContaining({ sessionSnapshot: { snapshotHash } }),
    ),
  );
  expect(await calls(page, "create_handoff")).toEqual([]);
});
