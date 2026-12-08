import type { Page } from "../support/test.js";
import type { Snapshot } from "../../../apps/mac/src/types.js";

declare global {
  interface Window {
    attentionFixture: {
      state: Snapshot;
      calls: { name: string; args?: Record<string, unknown> }[];
      failUploadPreview?: boolean;
      uploadReviewFailure?: string;
      uploadPreviewCount: number;
      fail?: Record<string, string>;
      failRecoveryId?: string;
    };
  }
}

export async function syncAttentionFixture(
  page: Page,
  options: {
    planUploadReview?: boolean;
    memoryUploadReview?: "legacy" | "held";
    sessionRecovery?: boolean;
    queuedPlanContent?: string;
    planUnavailable?: "deleted" | "missing";
  } = {},
) {
  await page.addInitScript((options) => {
    const resource = (
      id: string,
      title: string,
      kind: "skill" | "plan" | "session" | "memory",
      projectId = "one",
    ) => ({
      resourceId: id,
      projectId,
      kind,
      title,
      source: "codex" as const,
      logicalPath: `${kind}/${id}`,
      revision: 3,
      owner: "user",
      updatedBy: "user",
      updatedAt: "2026-11-13T10:00:00Z",
      deleted: false,
      hash: "shared-hash",
      files: [
        {
          path:
            kind === "skill"
              ? "SKILL.md"
              : kind === "session"
                ? "session.jsonl"
                : "content.md",
          hash: "shared-file",
          size: 30,
          executable: false,
        },
      ],
    });
    const skill = {
      ...resource("skill", "Writing guide", "skill"),
      sourceId: "product-source",
      source: "shared" as const,
      logicalPath: "writing-guide",
    };
    const plan = resource("plan", "Release checklist", "plan");
    const session = resource("session", "Implementation session", "session");
    const copy = resource("copy", "Implementation session (copy)", "session");
    const request = (
      id: string,
      title: string,
      status: "pending" | "approved",
      canReview: boolean,
      resourceId: string,
    ) => ({
      id,
      title,
      status,
      canReview,
      resourceId,
      projectId: "one",
      author: "user",
      type: "change" as const,
      unread: true,
      baseRevision: 2,
      policyRevision: 1,
      previewHash: "preview",
      createdAt: "2026-11-12T10:00:00Z",
    });
    const fixture: Window["attentionFixture"] = {
      calls: [],
      uploadPreviewCount: 0,
      state: {
        user: "user",
        config: { apiUrl: "https://fixture.invalid", syncMinutes: 15 },
        projects: [
          {
            id: "one",
            name: "Product",
            path: "/synthetic/product",
            role: "owner",
            governed: true,
          },
          { id: "two", name: "Docs", path: "/synthetic/docs", role: "owner" },
        ],
        resources: [
          skill,
          plan,
          session,
          copy,
          resource("foreign-plan", "Docs migration", "plan", "two"),
        ],
        bindings: [
          {
            resourceId: "skill",
            projectId: "one",
            installationState: "locally_modified",
            availableRevision: 3,
            paths: [
              "/synthetic/product/.agents/skills/writing",
              "/synthetic/product/.claude/skills/writing",
            ],
          },
        ],
        drafts: [
          {
            id: "local",
            projectId: "one",
            resource: {
              ...skill,
              files: [
                {
                  path: "SKILL.md",
                  hash: "local-file",
                  size: 30,
                  executable: false,
                },
              ],
            },
            status: "local",
            createdAt: "2026-11-13T11:00:00Z",
          },
          {
            id: "archived",
            projectId: "one",
            resource: {
              ...skill,
              title: "Earlier writing guide",
              files: [
                {
                  path: "SKILL.md",
                  hash: "archived-file",
                  size: 20,
                  executable: false,
                },
              ],
            },
            status: "dismissed",
            dismissalReason: "superseded",
            createdAt: "2026-11-10T10:00:00Z",
          },
        ],
        reviewRequests: [
          request("pending", "Writing guide", "pending", true, "skill"),
          request(
            "approved",
            "Project setup notes",
            "approved",
            true,
            "old-notes",
          ),
          request(
            "waiting",
            "Proposed team guide",
            "pending",
            false,
            "waiting-guide",
          ),
        ],
        errors: [
          {
            source: "skill",
            error:
              "Local skill edits preserved; resolve them before applying the shared update",
          },
          {
            source: "one:product-source:scan:skills/writing-guide",
            error:
              "Local skill edits preserved; resolve them before applying the shared update",
          },
          {
            source: "one:installation:skill",
            error:
              "Skill installation recovery pending; local copies preserved",
          },
          {
            source: "one:publish:pending",
            error: "Publication needs a fresh review",
          },
          { source: "foreign-plan", error: "403: Docs access changed" },
        ],
        outbox: [
          {
            id: "plan-upload",
            project: "one",
            resourceId: "plan",
            title: plan.title,
            kind: "plan",
            error:
              "409: Resource changed; refresh and review the exact version again",
          },
          {
            id: "foreign-upload",
            project: "two",
            resourceId: "foreign-plan",
            title: "Docs migration",
            kind: "plan",
            error: "403: Docs access changed",
          },
        ],
        conflicts: [
          {
            id: "session-conflict",
            resourceId: "session",
            revision: 3,
            author: "teammate",
            deviceId: "other-device",
            candidate: {
              ...session,
              files: [
                {
                  path: "session.jsonl",
                  hash: "other-transcript",
                  size: 60,
                  executable: false,
                },
              ],
            },
          },
        ],
        activity: [
          {
            id: "copy-event",
            type: "session_copied",
            resourceId: "session",
            copyId: "copy",
            author: "teammate",
            notifyOwner: "user",
          },
        ],
        sync: { online: true, lastSync: "2026-11-13T12:00:00Z" },
        daemon: { running: true },
        devices: [],
        deviceId: "device",
        background: true,
      },
    };
    if (options.sessionRecovery) {
      const titles = [
        "Release checklist",
        "Design walkthrough",
        "Desktop sync notes",
      ];
      const sessions = titles.map((title, i) => ({
        ...resource("recovery-" + i, title, "session"),
        access: {
          mode: "publish" as const,
          create: "publish" as const,
          governed: true,
          canShare: true,
          policyRevision: 1,
        },
        updatedAt: "2026-11-13T10:00:00Z",
        revision: i + 5,
      }));
      Object.assign(fixture.state, {
        resources: sessions.map((s) => ({ ...s, deleted: true, files: [] })),
        conflicts: sessions.map((s, i) => ({
          id: "candidate-" + i,
          resourceId: s.resourceId,
          revision: s.revision,
          author: s.owner,
          deviceId: "laptop",
          candidate: { ...s, updatedAt: "2026-11-13T11:0" + i + ":00Z" },
        })),
        devices: [
          {
            id: "laptop",
            name: "Work MacBook",
            seen_at: "2026-11-13T11:05:00Z",
          },
        ],
        drafts: [],
        errors: sessions.map((s) => ({
          source: s.resourceId,
          error: "Session conflict: choose Keep, Override, or Create copy",
        })),
        bindings: [],
        outbox: [],
        activity: [],
        reviewRequests: [],
      });
    }
    if (options.memoryUploadReview) {
      const memory = resource("memory", "Release notes", "memory");
      Object.assign(fixture.state, {
        resources: [memory],
        errors: [],
        conflicts: [],
        drafts: [],
        bindings: [],
        activity: [],
        reviewRequests: [],
        outbox: [
          {
            id: "memory-upload",
            project: "one",
            resourceId: memory.resourceId,
            title: memory.title,
            kind: memory.kind,
            reviewable: options.memoryUploadReview === "held",
            error:
              options.memoryUploadReview === "held"
                ? "409: This memory exceeds the service's consolidation limit. Review the queued snapshot."
                : "503: Memory consolidation pending: jev_context_limit",
          },
        ],
      });
    }
    if (options.planUploadReview) fixture.state.outbox[0].reviewable = true;
    if (options.planUnavailable === "deleted") plan.deleted = true;
    if (options.planUnavailable === "missing")
      fixture.state.resources = fixture.state.resources.filter(
        (resource) => resource.resourceId !== plan.resourceId,
      );
    Object.assign(window, {
      attentionFixture: fixture,
      isTauri: true,
      __TAURI_EVENT_PLUGIN_INTERNALS__: { unregisterListener: () => {} },
      __TAURI_INTERNALS__: {
        transformCallback: () => 1,
        unregisterCallback: () => {},
        invoke: async (name: string, args?: Record<string, unknown>) => {
          if (name === "snapshot")
            return options.sessionRecovery
              ? structuredClone(fixture.state)
              : fixture.state;
          if (name === "sync_progress") return { user: "user", progress: null };
          fixture.calls.push({ name, args });
          if (fixture.fail?.[name]) throw new Error(fixture.fail[name]);
          if (name === "resolve_session_recovery") {
            const current = fixture.state.resources.find(
              (r) => r.resourceId === args?.id,
            );
            if (
              !current ||
              current.revision !== args?.expectedRevision ||
              fixture.failRecoveryId === args?.id
            )
              throw new Error(
                "The session changed. Review it again before choosing.",
              );
            fixture.state.outbox.push({
              id: "queued-" + current.resourceId,
              sessionResolution: {
                conflictId: String(args?.conflictId),
                revision: current.revision,
              },
              project: current.projectId,
              resourceId: current.resourceId,
              error: null,
            });
            return;
          }
          if (name === "session_messages" && options.sessionRecovery)
            return { messages: [], total: 0, offset: 0 };
          if (name.startsWith("plugin:")) return null;
          if (name === "resource_command") {
            if (args?.action === "preview-upload") {
              if (options.planUnavailable)
                throw new Error(
                  "The shared plan is unavailable. The queued snapshot was kept.",
                );
              if (fixture.failUploadPreview)
                throw new Error(
                  "Cloud unavailable; the queued snapshot was kept",
                );
              fixture.uploadPreviewCount++;
              if (options.memoryUploadReview)
                return {
                  previewToken: `review-${fixture.uploadPreviewCount}`,
                  title: "Release notes",
                  kind: "memory",
                  files: {
                    "memory.md":
                      "Document the release decision and the rollback steps in the handoff.",
                  },
                  afterManifest: [
                    {
                      path: "memory.md",
                      hash: "memory-snapshot",
                      binary: false,
                    },
                  ],
                  note: "This service cannot consolidate the queued edit. Keep this snapshot as a private draft to revise it, or retry the original upload after the service supports owner review.",
                };
              return {
                previewToken: `review-${fixture.uploadPreviewCount}`,
                title: plan.title,
                kind: "plan",
                revision: 3,
                before: {
                  "content.md": "# Shared checklist\nShared milestone\n",
                },
                files: {
                  "content.md":
                    options.queuedPlanContent ??
                    "# Queued checklist\nQueued milestone\n",
                },
                beforeManifest: [
                  { path: "content.md", hash: "shared-plan", binary: false },
                ],
                afterManifest: [
                  { path: "content.md", hash: "queued-plan", binary: false },
                ],
                note: "Only this queued snapshot will be resent against the reviewed shared version. It replaces that shared plan after sync. Files on this Mac are kept; later local edits are not included.",
              };
            }
            if (
              args?.action === "keep-upload-local" &&
              options.memoryUploadReview
            ) {
              fixture.state.outbox = fixture.state.outbox.filter(
                (row) => row.id !== "memory-upload",
              );
              return { status: "local" };
            }
            if (args?.action === "retry-upload") {
              if (fixture.uploadReviewFailure)
                throw new Error(fixture.uploadReviewFailure);
              fixture.state.outbox[0].error = null;
              fixture.state.outbox[0].reviewable = false;
              return { status: "queued", requestId: "reviewed-upload" };
            }
          }
          if (name === "governance_command") {
            const input = args?.input as Record<string, unknown> | undefined;
            if (args?.action === "catalog")
              return {
                owner: true,
                governed: true,
                policyRevision: 1,
                policy: {},
                access: {},
                members: [
                  { id: "user", role: "owner" },
                  { id: "teammate", role: "member" },
                ],
                memberRules: [],
                resourceRules: [],
                resourceCount: fixture.state.resources.length,
                requests:
                  fixture.state.reviewRequests?.filter(
                    (r) => r.projectId === input?.projectId,
                  ) ?? [],
              };
            if (args?.action === "draft") {
              const draft = fixture.state.drafts!.find(
                (d) => d.id === input?.id,
              )!;
              return {
                draft,
                files: {
                  "SKILL.md":
                    draft.id === "archived"
                      ? "# Preserved older instructions\n"
                      : "# Local instructions\n",
                },
                before: { "SKILL.md": "# Shared instructions\n" },
                related: [],
                canPublish: true,
                baseRevision: 3,
              };
            }
            if (args?.action === "request")
              return {
                request: fixture.state.reviewRequests!.find(
                  (r) => r.id === input?.id,
                ),
                files: { "SKILL.md": "# Reviewed instructions\n" },
                before: {},
              };
          }
          if (name === "inspect_resource")
            return {
              content:
                "---\nname: writing-guide\ndescription: Shared writing guidance\n---\n# Writing guide\n",
              previous: null,
              paths: [],
            };
          if (name === "skill_usage") return { items: [], partial: false };
          if (name === "session_display_title") return "Implementation session";
          if (name === "list_local_resources")
            return { items: [], nextOffset: null };
          return {};
        },
      },
    });
  }, options);
}
