import type { Page } from "../support/test.js";
import type { Snapshot, SyncReceipt } from "../../../apps/mac/src/types.js";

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
    /** This user became a consumer in Product after queuing. */
    consumer?: boolean;
    /**
     * The service records receipts: the latest upload of each item, none yet,
     * or the latest uploads while nothing else needs you or waits to sync.
     */
    receipts?: "recent" | "empty" | "idle";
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
            role: options.consumer ? "member" : "owner",
            governed: true,
            ...(options.consumer && {
              knowledgeRoles: true,
              knowledgeRole: "consumer",
            }),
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
    if (options.receipts === "empty") fixture.state.receipts = [];
    if (options.receipts === "recent" || options.receipts === "idle") {
      // Updated before the fixture's other items, which Home lists first.
      const uploaded = [
        resource("notes", "Release notes", "memory"),
        resource("conventions", "Team conventions", "memory"),
        resource("deploy", "Deploy notes", "memory"),
        resource("glossary", "Glossary", "memory"),
        resource(
          "handbook",
          "Onboarding handbook for contributors joining the desktop, service and documentation teams",
          "memory",
        ),
        resource("roadmap", "Quarterly roadmap", "plan", "two"),
        resource("style", "API style guide", "memory"),
        resource("changelog", "Changelog", "memory"),
        resource("runbook", "Incident runbook", "memory"),
        resource("release", "Release script", "skill"),
        resource("checklist", "Onboarding checklist", "plan"),
      ].map((item) => ({ ...item, updatedAt: "2026-10-01T10:00:00Z" }));
      fixture.state.resources.push(...uploaded);
      const items = new Map(
        fixture.state.resources.map((r) => [r.resourceId, r]),
      );
      // Each item's latest upload, newest first, with its age in minutes.
      const decided: [string, SyncReceipt["outcome"], string | null, number][] =
        [
          ["skill", "rejected", "skill_merge_conflict", 2],
          ["session", "held", "conflict", 6],
          ["notes", "merged", null, 12],
          ["handbook", "held", "review", 20],
          ["foreign-plan", "kept", null, 35],
          ["plan", "kept", null, 50],
          ["conventions", "held", "memory_hold", 60],
          ["deploy", "rejected", "credential_detected", 2 * 60],
          ["glossary", "dropped", "rejected_in_review", 3 * 60],
          ["roadmap", "dropped", "stale_in_review", 5 * 60],
          ["style", "dropped", "superseded", 8 * 60],
          ["changelog", "dropped", "unchanged", 26 * 60],
          ["runbook", "rejected", "intake_retries_exhausted", 50 * 60],
          ["release", "rejected", "skill_merge_conflict", 74 * 60],
          ["checklist", "rejected", "upload_conflict", 98 * 60],
        ];
      fixture.state.receipts = decided.map(
        ([resourceId, outcome, reason, minutes], i) => {
          const item = items.get(resourceId)!;
          return {
            id: `receipt-${i}`,
            projectId: item.projectId,
            resourceId,
            kind: item.kind,
            outcome,
            reason,
            decidedAt: new Date(Date.now() - minutes * 60_000).toISOString(),
          };
        },
      );
    }
    if (options.receipts === "idle")
      Object.assign(fixture.state, {
        errors: [],
        outbox: [],
        conflicts: [],
        bindings: [],
        drafts: [],
        reviewRequests: [],
        activity: [],
      });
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
            // Tauri rejects with the native error's text.
            if (args?.action === "preview-upload") {
              if (options.planUnavailable)
                throw "The shared plan is unavailable or its identity changed. The queued snapshot was kept.";
              // Failures that a retry can fix. A memory review reads only
              // this Mac, so it waits only for a sync to let go of the
              // workspace; a plan review also reads the shared plan.
              if (fixture.failUploadPreview)
                throw options.memoryUploadReview
                  ? "A sync or project operation is in progress. Wait for it to finish and try again."
                  : "Cloud unavailable; local work stays queued";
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
                  note: options.consumer
                    ? "This service cannot consolidate the queued edit. Keep this snapshot as a private draft to revise it."
                    : "This service cannot consolidate the queued edit. Keep this snapshot as a private draft to revise it, or retry the original upload after the service supports owner review.",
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
                note: options.consumer
                  ? "This snapshot won’t be sent. Ask the project’s Owner or an Admin to make you a contributor, then open this review again and queue it. Files on this Mac are kept; later local edits are not included."
                  : "Only this queued snapshot will be resent against the reviewed shared version. It replaces that shared plan after sync. Files on this Mac are kept; later local edits are not included.",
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
