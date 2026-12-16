// @vitest-environment jsdom
import type { Resource, ReviewRequest } from "@portable/protocol";
import { describe, expect, test } from "vitest";
import type {
  LocalDraft,
  Snapshot,
  SyncQueueEntry,
  SyncReceipt,
} from "../../types.js";
import {
  presentNow,
  resolveSyncPanel,
  type NeedsYouGroup,
  type SyncPanelInput,
} from "./sync-panel-model.js";
import { lastSyncLabel, queueStateLabel } from "./sync-queue.js";

const now = Date.parse("2026-11-20T12:00:00Z");
const minutes = (n: number) => new Date(now + n * 60_000).toISOString();

const base: Snapshot = {
  user: "me",
  config: { apiUrl: "https://test.local", syncMinutes: 15 },
  projects: [
    { id: "one", name: "Product", role: "owner", path: "/Users/me/product" },
    { id: "two", name: "Docs", role: "owner", path: "/Users/me/docs" },
  ],
  resources: [],
  bindings: [],
  conflicts: [],
  activity: [],
  outbox: [],
  errors: [],
  sync: { online: true, lastSync: minutes(-5) },
  daemon: { running: true },
  devices: [],
  deviceId: "device",
  background: true,
};

const resource = (
  resourceId: string,
  projectId: string,
  kind: Resource["kind"],
  title: string,
) =>
  ({
    resourceId,
    projectId,
    kind,
    title,
    source: "codex",
    logicalPath: `${kind}/${resourceId}`,
    files: [],
    deleted: false,
    owner: "me",
    updatedBy: "me",
    updatedAt: minutes(-60),
    hash: "hash",
    revision: 1,
  }) as Resource;

const entry = (
  projectId: string,
  extra: Partial<SyncQueueEntry> = {},
): SyncQueueEntry => ({
  projectId,
  state: "queued",
  reason: "timer",
  attempts: 0,
  notBefore: null,
  ...extra,
});

const conflicted: Partial<Snapshot> = {
  resources: [resource("session", "one", "session", "Implementation session")],
  conflicts: [
    {
      id: "conflict",
      resourceId: "session",
      revision: 2,
      author: "sam",
      deviceId: "other",
      candidate: resource(
        "session",
        "one",
        "session",
        "Implementation session",
      ),
    },
  ],
};

function panel(
  overrides: Partial<Snapshot> = {},
  queue: SyncQueueEntry[] = [],
  input: Partial<SyncPanelInput> = {},
) {
  return resolveSyncPanel({
    state: { ...base, ...overrides },
    projectId: "one",
    queue,
    now,
    memberName: (id) => (id === "sam" ? "Sam" : id),
    ...input,
  });
}

const simpleRow = (row: NeedsYouGroup["rows"][number]) => {
  if (row.kind === "sessionRecovery")
    throw new Error("Expected a single-action row");
  return row;
};
const rows = (result: ReturnType<typeof panel>) =>
  result.needsYou.flatMap((group) => group.rows.map(simpleRow));

function recoverySessions(ids: string[], projectId = "one") {
  const resources = ids.map((id) => ({
    ...resource(id, projectId, "session", id),
    deleted: true,
  }));
  const conflicts = resources.map((r) => ({
    id: `incoming-${r.resourceId}`,
    resourceId: r.resourceId,
    revision: r.revision,
    author: r.owner,
    deviceId: "laptop",
    candidate: {
      ...r,
      deleted: false,
      files: [
        { path: "session.jsonl", hash: "file", size: 1, executable: false },
      ],
    },
  }));
  return { resources, conflicts };
}

describe("Now priority", () => {
  test("no account shows only Sign in, whatever else is happening", () => {
    const result = panel(
      { user: null, ...conflicted },
      [entry("one", { state: "running" })],
      {
        actionError: {
          title: "Prior account action",
          error: "Private details",
        },
        refreshError: "Prior account refresh",
      },
    );
    expect(result.now).toEqual({ kind: "signedOut" });
    expect(result.tabs).toEqual([]);
    expect(result.needsYou).toEqual([]);
    expect(result.upNext).toEqual([]);
    expect(presentNow(result.now, now).action?.label).toBe("Sign in");
  });

  test("a lost sign-in reported by the producer outranks sync off and progress", () => {
    const result = panel(
      {
        sync: { online: false, error: "401: expired", reason: "signedOut" },
        daemon: { running: false },
      },
      [entry("one", { state: "running" })],
    );
    expect(result.now.kind).toBe("signedOut");
    expect(result.chip.label).toBe("Signed out");
  });

  test("a cached account with expired credentials shows only recovery errors", () => {
    const result = panel(
      {
        ...conflicted,
        sync: { online: false, reason: "signedOut", error: "Expired session" },
      },
      [entry("one")],
      {
        actionError: {
          title: "Couldn’t open sign-in",
          error: "Keychain is locked",
        },
        refreshError: "Workspace read failed",
      },
    );
    expect(result.now.kind).toBe("signedOut");
    expect(result.tabs).toEqual(["needsYou"]);
    expect(result.upNext).toEqual([]);
    expect(result.chip.count).toBe(2);
    expect(rows(result).map((row) => [row.reason, row.action])).toEqual([
      ["Keychain is locked", { kind: "dismissError" }],
      ["Workspace read failed", { kind: "refresh" }],
    ]);
  });

  test("sync off keeps reviews reachable but hides the queue and the switcher", () => {
    const result = panel({ daemon: { running: false }, ...conflicted }, [
      entry("two"),
    ]);
    expect(result.now.kind).toBe("syncOff");
    expect(result.tabs).toEqual(["needsYou"]);
    expect(result.upNext).toEqual([]);
    expect(rows(result).map((row) => row.label)).toEqual(["Resolve"]);
    expect(presentNow(result.now, now)).toMatchObject({
      heading: "Sync is off",
      detail: "Background sync is off",
      action: { label: "Turn on", run: { kind: "turnOn" } },
    });
  });

  test("account error + syncing: the failure takes the Now block and the running project moves to Up next", () => {
    const result = panel(
      {
        sync: {
          online: false,
          error: "503: Service unavailable",
          reason: "service",
        },
        syncProgress: {
          projectId: "one",
          label: "Uploading changes",
          completed: 2,
          total: 8,
          direction: "upload",
        },
      },
      [
        entry("one", { state: "running" }),
        entry("two", { state: "waiting", notBefore: minutes(1) }),
      ],
    );
    expect(result.now).toMatchObject({ kind: "accountError" });
    expect(presentNow(result.now, now)).toMatchObject({
      icon: "cloudOff",
      tone: "amber",
      heading: "Can’t connect",
      detail: "503: Service unavailable · Next try in 1 min",
      action: { label: "Retry", run: { kind: "syncNow" } },
    });
    expect(result.upNext.map((row) => [row.name, row.pill])).toEqual([
      ["Product", "Syncing"],
      ["Docs", "Retry in 1 min"],
    ]);
    expect(result.chip.name).toBe("Can’t connect");
  });

  test("an account error without a scheduled retry shows the error itself", () => {
    const result = panel({
      sync: { online: false, error: "503: Service unavailable" },
    });
    expect(presentNow(result.now, now).detail).toBe("503: Service unavailable");
  });

  test("offline + queued + needs you: no action, queued work says Offline, the panel opens on Needs you", () => {
    const result = panel(
      {
        sync: {
          online: false,
          error: "Cloud unavailable; local work stays queued",
          reason: "offline",
        },
        ...conflicted,
      },
      [entry("two"), entry("one", { state: "waiting", notBefore: minutes(3) })],
    );
    expect(result.now.kind).toBe("offline");
    expect(presentNow(result.now, now).action).toBeNull();
    expect(result.upNext.map((row) => [row.pill, row.tone])).toEqual([
      ["Offline", "neutral"],
      ["Offline", "neutral"],
    ]);
    expect(result.defaultTab).toBe("needsYou");
    expect(result.tabs).toEqual(["needsYou", "upNext"]);
    expect(result.chip).toMatchObject({
      label: "Offline",
      name: "Offline, 1 item needs you",
      count: 1,
    });
  });

  test("stopping outranks the transfer it interrupts and disables Stop", () => {
    const result = panel(
      {
        syncProgress: {
          projectId: "one",
          label: "Uploading changes",
          detail: "Product · AGENTS.md",
          completed: 2,
          total: 8,
        },
      },
      [entry("one", { state: "running", cancelRequested: true }), entry("two")],
    );
    expect(result.now).toEqual({
      kind: "stopping",
      projectName: "Product",
      item: "AGENTS.md",
    });
    expect(presentNow(result.now, now)).toMatchObject({
      icon: "ring",
      heading: "Stopping…",
      detail: "Product · Finishing AGENTS.md",
      action: { label: "Stop", run: null },
    });
    expect(result.upNext.map((row) => row.name)).toEqual(["Docs"]);
  });

  test("a measurable upload shows its direction, count, item and Stop for its project", () => {
    const result = panel(
      {
        syncProgress: {
          projectId: "one",
          label: "Uploading changes",
          detail: "Product · AGENTS.md",
          completed: 2,
          total: 8,
          direction: "upload",
        },
      },
      [entry("one", { state: "running" })],
    );
    expect(presentNow(result.now, now)).toEqual({
      icon: "upload",
      heading: "Uploading changes",
      detail: "Product · 2 of 8 changes · AGENTS.md",
      progress: { label: "Uploading changes", completed: 2, total: 8 },
      action: {
        label: "Stop",
        accessibleLabel: "Stop sync for Product",
        run: { kind: "cancel", projectId: "one" },
      },
    });
    expect(result.upNext).toEqual([]);
    expect(result.chip).toMatchObject({ label: "Syncing", count: 0 });
  });

  test("download direction picks its icon from the field, not the label", () => {
    const result = panel(
      {
        syncProgress: {
          projectId: "one",
          label: "Applying updates on this Mac",
          detail: "Product · plan.md",
          completed: 5,
          total: 12,
          direction: "download",
        },
      },
      [entry("one", { state: "running" })],
    );
    expect(presentNow(result.now, now)).toMatchObject({
      icon: "download",
      detail: "Product · 5 of 12 updates · plan.md",
    });
    const legacy = panel({
      syncProgress: { label: "Downloading updates", completed: 1, total: 4 },
    });
    expect(presentNow(legacy.now, now).icon).toBe("sync");
  });

  test("an unknown total is checking, and a different project's phase is never attributed", () => {
    const unknown = panel(
      {
        syncProgress: {
          projectId: "one",
          label: "Checking local files",
          detail: "Product · .agents/skills/writing/SKILL.md",
          completed: 0,
          total: null,
        },
      },
      [entry("one", { state: "running" })],
    );
    expect(unknown.now).toEqual({
      kind: "checking",
      projectName: "Product",
      label: "Checking local files",
      detail: "Product · .agents/skills/writing/SKILL.md",
      stop: "one",
    });
    const stale = panel(
      {
        syncProgress: {
          projectId: "two",
          label: "Downloading updates",
          detail: "Docs-only phase",
          completed: 4,
          total: 5,
        },
      },
      [entry("one", { state: "running" })],
    );
    expect(stale.now).toEqual({
      kind: "checking",
      projectName: "Product",
      label: "Preparing sync",
      detail: "Product",
      stop: "one",
    });
    const workspace = panel({
      syncProgress: { label: "Waiting for sync to start…" },
    });
    expect(workspace.now).toMatchObject({ detail: "2 projects", stop: null });
    expect(presentNow(workspace.now, now).action).toEqual({
      label: "Stop",
      run: null,
    });
  });

  test("waiting to retry outranks pending changes and uses the Up next wording", () => {
    const result = panel(
      { outbox: [{ id: "a", project: "one", error: null }] },
      [entry("two", { state: "waiting", notBefore: minutes(3) })],
    );
    expect(presentNow(result.now, now)).toMatchObject({
      icon: "clock",
      tone: "amber",
      heading: "Waiting to retry",
      detail: "Retry in 3 min",
      action: { label: "Sync now" },
    });
    expect(result.upNext[0]).toMatchObject({
      pill: "Retry in 3 min",
      tone: "amber",
      cancel: "two",
    });
    expect(result.chip.label).toBe("Waiting to retry");
  });

  test("queued work and a scheduled first sync stay visible after a successful sync", () => {
    const scheduled = entry("two", {
      state: "scheduled",
      notBefore: minutes(5),
    });
    const first = panel({}, [scheduled]);
    expect(first.chip.label).toBe("First sync scheduled");
    expect(first.upNext[0].title).toBe(
      `First sync scheduled for ${new Date(minutes(5)).toLocaleString()}`,
    );
    expect(presentNow(first.now, now)).toMatchObject({
      heading: "First sync scheduled",
      detail: "Starts in 5 min",
      action: null,
    });

    const ready = panel({}, [scheduled, entry("one")]);
    expect(ready.chip.label).toBe("Queued");
    expect(presentNow(ready.now, now)).toMatchObject({
      heading: "Sync queued",
      detail: "1 project waiting to sync",
    });
  });

  test("pending changes, connecting, never synced and up to date", () => {
    const pending = panel({
      outbox: [
        { id: "a", project: "one", error: null },
        { id: "b", project: "two", error: null },
        { id: "c", project: "two", error: null },
      ],
    });
    expect(presentNow(pending.now, now)).toMatchObject({
      heading: "3 changes waiting",
      detail: "They upload on the next sync",
    });
    expect(pending.chip).toMatchObject({
      label: "Pending",
      name: "Changes pending",
    });
    const connecting = panel({ sync: null });
    expect(presentNow(connecting.now, now)).toMatchObject({
      heading: "Connecting…",
      action: null,
    });
    const never = panel({ sync: { online: true } });
    expect(presentNow(never.now, now)).toMatchObject({
      heading: "Connected",
      detail: "Not synced yet",
      action: { label: "Sync now" },
    });
    const current = panel();
    expect(presentNow(current.now, now)).toMatchObject({
      icon: "check",
      heading: "Up to date",
      detail: "Synced 5 min ago · 2 projects",
    });
    expect(current.tabs).toEqual([]);
    expect(current.chip).toEqual({
      label: "Up to date",
      name: "Up to date",
      indicator: { kind: "dot", tone: "green" },
      count: 0,
    });
  });
});

describe("Needs you", () => {
  test("counts recovery episodes once and keeps single conflicts in their own project", () => {
    const pair = recoverySessions(["a", "b"], "two");
    const single = recoverySessions(["c"]);
    const state = {
      resources: [...pair.resources, ...single.resources],
      conflicts: [...pair.conflicts, ...single.conflicts],
    };
    for (const projectId of ["one", "two"]) {
      const result = panel(state, [], { projectId });
      expect(result.needsYouCount).toBe(2);
      expect(result.chip.name).toBe("Needs you, 2 items");
      expect(result.needsYou).toMatchObject([
        {
          projectId: "one",
          label: "Product",
          rows: [
            {
              kind: "conflict",
              action: { kind: "open", resourceId: "c", projectId: "one" },
            },
          ],
        },
        {
          projectId: "two",
          label: "Docs",
          rows: [
            {
              kind: "sessionRecovery",
              projectId: "two",
              episode: {
                device: "laptop",
                sessions: [
                  { id: "a", conflictId: "incoming-a", revision: 1 },
                  { id: "b", conflictId: "incoming-b", revision: 1 },
                ],
              },
            },
          ],
        },
      ]);
    }
    const teammate = panel({ ...state, user: "teammate" });
    expect(teammate.needsYouCount).toBe(3);
    expect(rows(teammate).map(({ kind }) => kind)).toEqual([
      "conflict",
      "conflict",
      "conflict",
    ]);
    expect(panel({ ...state, user: null }).needsYou).toEqual([]);
  });

  test("a queued session decision covers only its exact conflict and expected diagnostics", () => {
    const state = recoverySessions(["a"]);
    const choice = {
      id: "choice",
      error: null,
      resourceId: "a",
      project: "one",
      sessionResolution: { conflictId: "incoming-a", revision: 1 },
    };
    const errors = [
      {
        source: "a",
        error: "Session conflict: choose Keep, Override, or Create copy",
      },
      {
        source: "a",
        error: "Local changes are queued; incoming version staged",
      },
    ];
    expect(panel({ ...state, outbox: [choice], errors }).needsYouCount).toBe(0);
    const stillNeedsAttention: Partial<Snapshot>[] = [
      { outbox: [{ ...choice, project: "two" }] },
      { outbox: [{ ...choice, error: "503: Service unavailable" }] },
      {
        outbox: [
          { ...choice, sessionResolution: { conflictId: "new", revision: 1 } },
        ],
      },
      { resources: [{ ...state.resources[0], revision: 2 }] },
      { resources: [{ ...state.resources[0], deleted: false }] },
      { conflicts: [{ ...state.conflicts[0], revision: 2 }] },
      { conflicts: [...state.conflicts, { ...state.conflicts[0], id: "new" }] },
      { errors: [...errors, { source: "a", error: "Another problem" }] },
    ];
    for (const overrides of stillNeedsAttention)
      expect(
        panel({ ...state, errors, outbox: [choice], ...overrides }).needsYou[0]
          .rows[0].kind,
      ).toBe("conflict");
  });

  test("a held memory opens its frozen snapshot during a project retry", () => {
    const result = panel(
      {
        resources: [resource("memory", "two", "memory", "Release notes")],
        outbox: [
          {
            id: "memory-upload",
            project: "two",
            resourceId: "memory",
            kind: "memory",
            reviewable: true,
            error: "503: Memory consolidation pending: jev_context_limit",
          },
        ],
      },
      [entry("two", { state: "waiting" })],
    );
    expect(result.needsYou).toMatchObject([
      {
        projectId: "two",
        rows: [
          {
            kind: "queuedUpload",
            heading: "Release notes",
            label: "Review",
            action: { kind: "reviewUpload", uploadId: "memory-upload" },
          },
        ],
      },
    ]);
  });

  test("names each project group regardless of the selected project", () => {
    const both = panel({
      resources: [
        ...conflicted.resources!,
        resource("guide", "two", "skill", "Writing guide"),
      ],
      conflicts: conflicted.conflicts,
      outbox: [
        {
          id: "up",
          project: "two",
          resourceId: "guide",
          error: "503: Service unavailable",
        },
      ],
    });
    expect(
      both.needsYou.map((group) => [
        group.label,
        group.rows
          .map(simpleRow)
          .map((row) => `${row.heading} / ${row.reason} / ${row.label}`),
      ]),
    ).toEqual([
      [
        "Product",
        ["Implementation session / Edited here and in the team copy / Resolve"],
      ],
      [
        "Docs",
        [
          "Writing guide / Upload failed · 503: Service unavailable / Retry project uploads",
        ],
      ],
    ]);
    expect(simpleRow(both.needsYou[1].rows[0]).accessibleLabel).toBe(
      "Retry project uploads for Docs",
    );
    expect(both.chip).toMatchObject({
      label: "Needs you",
      name: "Needs you, 2 items",
      indicator: { kind: "dot", tone: "amber" },
    });
    expect(panel(conflicted).needsYou[0].label).toBe("Product");
    expect(panel(conflicted, [], { projectId: "two" }).needsYou[0].label).toBe(
      "Product",
    );
  });

  test("a project with a missing folder comes first and keeps its other notifications", () => {
    const result = panel(
      {
        ...conflicted,
        projects: [
          base.projects[0],
          { ...base.projects[1], folderState: "reconnect" },
          {
            id: "three",
            name: "Site",
            role: "owner",
            path: "/Users/me/site",
            folderState: "reconnect",
          },
        ],
        resources: [
          ...conflicted.resources!,
          resource("notes", "two", "plan", "Docs notes"),
        ],
        outbox: [
          {
            id: "up",
            project: "two",
            resourceId: "notes",
            error: "403: Docs access changed",
          },
        ],
      },
      [],
      { refreshError: "Snapshot unavailable" },
    );
    expect(
      result.needsYou.map(({ projectId, rows }) => [
        projectId,
        rows.map((row) => row.kind),
      ]),
    ).toEqual([
      ["two", ["folder", "uploadRejected"]],
      ["three", ["folder"]],
      [null, ["refreshError"]],
      ["one", ["conflict"]],
    ]);
    expect(result.needsYouCount).toBe(5);
  });

  test("a missing folder absorbs its scan errors and keeps the project's other rows", () => {
    const result = panel({
      projects: [
        {
          id: "one",
          name: "Product",
          role: "owner",
          sources: [
            {
              id: "src",
              name: "docs",
              path: "/Users/me/code/docs",
              folderState: "reconnect",
            },
          ],
        },
      ],
      errors: [
        {
          source: "one:src:scan:skills/x",
          error: "Connected folder unavailable; deletions paused",
        },
        { source: "notes", error: "Connected folder changed or unavailable" },
      ],
      resources: [resource("notes", "one", "plan", "Release notes")],
      bindings: [
        {
          resourceId: "notes",
          projectId: "one",
          installationState: "update_available",
        },
      ],
    });
    expect(rows(result).map((row) => row.kind)).toEqual(["folder", "review"]);
    expect(rows(result)[0]).toEqual({
      key: "one:folder:src",
      kind: "folder",
      heading: "Project folder",
      reason: "~/code/docs can’t be found",
      label: "Reconnect",
      action: {
        kind: "reconnect",
        projectId: "one",
        sourceId: "src",
        path: "/Users/me/code/docs",
      },
    });
  });

  test("a missing folder keeps the teammate decision and conflict on affected resources", () => {
    const result = panel({
      ...conflicted,
      projects: [{ ...base.projects[0], folderState: "reconnect" }],
      resources: [
        ...conflicted.resources!,
        resource("guide", "one", "skill", "Writing guide"),
      ],
      reviewRequests: [
        {
          id: "review",
          resourceId: "guide",
          projectId: "one",
          title: "Writing guide",
          author: "sam",
          type: "change",
          status: "pending",
          canReview: true,
          unread: true,
          createdAt: minutes(-5),
          baseRevision: 1,
          policyRevision: 1,
          previewHash: "hash",
        },
      ],
      errors: ["guide", "session"].map((source) => ({
        source,
        error:
          "Connected folder changed or unavailable; reconnect it in Settings",
      })),
    });
    expect(rows(result).map((row) => row.kind)).toEqual([
      "folder",
      "request",
      "conflict",
    ]);
  });

  test("a missing source only absorbs its own errors and keeps an independent diagnostic on the same resource", () => {
    const result = panel({
      projects: [
        {
          ...base.projects[0],
          sources: [
            {
              id: "missing",
              name: "Missing",
              path: "/missing",
              folderState: "reconnect",
            },
            {
              id: "other",
              name: "Other",
              path: "/other",
              folderState: "connected",
            },
          ],
        },
      ],
      resources: [
        { ...resource("notes", "one", "plan", "Notes"), sourceId: "missing" },
      ],
      errors: [
        {
          source: "one:missing:scan:notes",
          error: "Connected folder unavailable",
        },
        { source: "notes", error: "Local contents need repair" },
        {
          source: "one:other:scan:skills/x",
          error: "Installation folder changed",
        },
      ],
    });
    expect(rows(result).map((row) => [row.kind, row.reason])).toEqual([
      ["folder", "/missing can’t be found"],
      ["issue", "Local contents need repair"],
      ["projectIssue", "Installation folder changed"],
    ]);
  });

  test("only a project's automatically retried uploads leave Needs you during backoff", () => {
    const uploads = [
      { id: "temporary", project: "one", error: "503: Busy" },
      { id: "rate", project: "one", error: "429: Slow down" },
      {
        id: "network",
        project: "one",
        error: "Transport interruption",
        transientFailure: true,
      },
      { id: "local", project: "one", error: "Local upload: missing files" },
      {
        id: "upgrade",
        project: "one",
        error: "Update the Thencee service to share Pi sessions.",
      },
      { id: "credentials", project: "one", error: "401: Expired credentials" },
      {
        id: "manual",
        project: "one",
        error: "503: Busy",
        transientFailure: false,
      },
      { id: "other", project: "two", error: "503: Busy" },
      { id: "rejected", project: "one", error: "413: Too large" },
    ].map((upload) => ({ ...upload, resourceId: upload.id, title: upload.id }));
    const state = { outbox: uploads };
    const result = panel(state, [
      entry("one", { state: "waiting", notBefore: minutes(4) }),
    ]);
    expect(
      rows(result)
        .map((row) => row.heading)
        .sort(),
    ).toEqual([
      "credentials",
      "local",
      "manual",
      "other",
      "rejected",
      "upgrade",
    ]);
    expect(result.needsYouCount).toBe(6);
    expect(rows(panel(state))).toHaveLength(uploads.length);
    expect(
      rows(
        panel({ ...state, daemon: { running: false } }, [
          entry("one", { state: "waiting" }),
        ]),
      ),
    ).toHaveLength(uploads.length);
  });

  test("a legacy transport failure follows the matching offline status only", () => {
    const state: Partial<Snapshot> = {
      sync: {
        online: false,
        reason: "offline",
        error: "Connection interrupted",
      },
      outbox: [
        {
          id: "network",
          title: "Network",
          project: "one",
          error: "Connection interrupted",
        },
        {
          id: "other",
          title: "Other",
          project: "one",
          error: "Different local error",
        },
      ],
    };
    const queue = [entry("one", { state: "waiting", notBefore: minutes(4) })];
    expect(rows(panel(state, queue)).map((row) => row.heading)).toEqual([
      "Other",
    ]);
    expect(
      rows(panel(state, [{ ...queue[0], cancelRequested: true }])),
    ).toHaveLength(2);
  });

  test("an automatic upload retry keeps a manual rejection, review and independent error on the same resource", () => {
    const ids = ["a", "b", "c"];
    const result = panel(
      {
        resources: ids.map((id) => resource(id, "one", "plan", id)),
        outbox: [
          ...ids.map((id) => ({
            id,
            project: "one",
            resourceId: id,
            error: "503: Busy",
          })),
          {
            id: "rejected",
            project: "one",
            resourceId: "a",
            error: "403: Denied",
          },
          {
            id: "held",
            project: "one",
            resourceId: "b",
            kind: "plan",
            reviewable: true,
            error: "409: Changed",
          },
        ],
        errors: [
          { source: "c", error: "503: Busy" },
          { source: "one:installation:c", error: "Couldn’t read local file" },
        ],
      },
      [entry("one", { state: "waiting", notBefore: minutes(3) })],
    );
    expect(
      rows(result).map((row) => [row.heading, row.kind, row.reason]),
    ).toEqual([
      ["b", "queuedUpload", "Upload held for review"],
      ["a", "uploadRejected", "Rejected by server · 403: Denied"],
      ["c", "issue", "Couldn’t read local file"],
    ]);
  });

  test("a consumer reads why the service refused their upload", () => {
    const rejected = (role: "consumer" | "contributor", error: string) =>
      rows(
        panel({
          projects: [
            { ...base.projects[0], knowledgeRoles: true, knowledgeRole: role },
          ],
          resources: [resource("a", "one", "plan", "Roadmap")],
          outbox: [{ id: "a", project: "one", resourceId: "a", error }],
        }),
      ).map((row) => row.reason);
    const refusal =
      "403: knowledge_role_consumer: Publishing requires permission; save a draft or submit a suggestion";
    const notice =
      "Rejected by server · You’re a consumer in this project. You can read and post in the Inbox, but not publish.";
    // The service's code decides, since the role on this Mac can be stale.
    expect(rejected("consumer", refusal)).toEqual([notice]);
    expect(rejected("contributor", refusal)).toEqual([notice]);
    const other = "403: Resource access denied";
    expect(rejected("consumer", other)).toEqual([
      `Rejected by server · ${other}`,
    ]);
    // A lost membership keeps its own message.
    expect(rejected("consumer", "403: not_member: Not a member")).toEqual([
      "Rejected by server · 403: not_member: Not a member",
    ]);
  });

  test("a consumer's local edits stay on this Mac without asking to be shared", () => {
    const edits = (role: "consumer" | "contributor") =>
      rows(
        panel({
          projects: [
            { ...base.projects[0], knowledgeRoles: true, knowledgeRole: role },
          ],
          resources: [resource("a", "one", "memory", "Saved learning")],
          drafts: [
            {
              id: "draft-a",
              projectId: "one",
              status: "local",
              createdAt: "2026-11-20T10:00:00Z",
              resource: resource("a", "one", "memory", "Saved learning"),
            },
          ],
        }),
      ).map((row) => [row.kind, row.reason]);
    expect(edits("contributor")).toEqual([
      ["review", "Local changes ready to share"],
    ]);
    expect(edits("consumer")).toEqual([]);
  });

  test("each attention item gets exactly one kind, in the registry order", () => {
    const resources = [
      resource("plan", "one", "plan", "Release notes"),
      resource("stale", "one", "plan", "Roadmap"),
      resource("pricing", "one", "plan", "Pricing plan"),
      resource("rejected", "one", "plan", "Changelog"),
      resource("big", "one", "session", "Design review session"),
      resource("codex", "one", "session", "Codex session"),
      resource("linked", "one", "skill", "Linked skill"),
      resource("continued", "one", "session", "Planning session"),
    ];
    const request: ReviewRequest = {
      id: "req",
      projectId: "one",
      resourceId: "pricing",
      title: "Pricing plan",
      author: "sam",
      type: "change",
      status: "pending",
      canReview: true,
      unread: true,
      createdAt: minutes(-10),
      baseRevision: 1,
      policyRevision: 1,
      previewHash: "hash",
    };
    const result = panel({
      projects: [base.projects[0]],
      resources,
      reviewRequests: [request],
      bindings: [
        {
          resourceId: "continued",
          projectId: "one",
          installationState: "update_available",
        },
      ],
      outbox: [
        {
          id: "held",
          project: "one",
          resourceId: "plan",
          kind: "plan",
          reviewable: true,
          error: "Queued plan upload needs review",
        },
        {
          id: "changed",
          project: "one",
          resourceId: "stale",
          kind: "plan",
          reviewable: true,
          error:
            "409: Resource changed; refresh and review the exact version again",
        },
        {
          id: "rejected",
          project: "one",
          resourceId: "rejected",
          error: "413: file too large",
        },
      ],
      errors: [
        { source: "big", error: "Session exceeds 128 MB" },
        { source: "codex", error: "Unsupported transcript format" },
        { source: "linked", error: "Package contains symlink" },
        { source: "one", error: "Project index is unreadable" },
      ],
    });
    expect(
      rows(result).map((row) => [row.kind, row.heading, row.reason, row.label]),
    ).toEqual([
      ["review", "Planning session", "Continued on another Mac", "Review"],
      ["queuedUpload", "Release notes", "Upload held for review", "Review"],
      ["request", "Pricing plan", "Sam requested your review", "Review"],
      [
        "sharedVersionChanged",
        "Roadmap",
        "Shared version changed since you queued it",
        "Review",
      ],
      [
        "uploadRejected",
        "Changelog",
        "Rejected by server · 413: file too large",
        "View",
      ],
      [
        "tooLarge",
        "Design review session",
        "Over 128 MB, stays on this Mac",
        "Open",
      ],
      ["unsupported", "Codex session", "Unsupported transcript format", "Open"],
      ["linkedFile", "Linked skill", "Linked file, stays on this Mac", "Open"],
      ["projectIssue", "Project sync", "Project index is unreadable", "Retry"],
    ]);
    const actions = Object.fromEntries(
      rows(result).map((row) => [row.kind, row.action]),
    );
    expect(actions.queuedUpload).toEqual({
      kind: "reviewUpload",
      uploadId: "held",
    });
    expect(actions.request).toEqual({ kind: "requests", projectId: "one" });
    expect(actions.uploadRejected).toEqual({
      kind: "open",
      projectId: "one",
      resourceId: "rejected",
    });
    expect(actions.projectIssue).toEqual({
      kind: "rescanProject",
      projectId: "one",
    });
  });

  test("an Only me skill that didn't arrive says why without offering a retry", () => {
    const failed = "Thencee couldn’t install this Only me skill on this Mac.";
    const result = panel({
      projects: [base.projects[0]],
      errors: [
        { source: "one:only-me-skill:tools-id:team:tools", error: failed },
        { source: "one:only-me-skill:notes-id:", error: failed },
      ],
    });
    expect(
      rows(result).map((row) => [
        row.kind,
        row.heading,
        row.reason,
        row.action,
      ]),
    ).toEqual([
      ["onlyMeSkill", "team:tools", failed, null],
      ["onlyMeSkill", "Only me skill", failed, null],
    ]);
  });

  test("scan recovery works before the item has a resource ID", () => {
    const errors = [
      {
        source: "one:source:repo:scan:/Users/me/chats/big.jsonl",
        error: "Session exceeds 128 MB; source preserved",
      },
      {
        source: "one:repo:scan:plans:/Users/me/chats/plans:old.jsonl",
        error: "Unsupported transcript format",
      },
      { source: "one:scan:skills/writing", error: "Package contains symlink" },
      {
        source: "one:scan:/Users/me/chats/corrupt.jsonl",
        error: "Unknown or corrupt native transcript; source preserved",
      },
      {
        source: "one:metadata:/not-a-scan-path",
        error: "Unsupported metadata format",
      },
    ];
    const byHeading = new Map(
      rows(panel({ errors })).map((row) => [row.heading, row]),
    );
    expect(byHeading.get("~/chats/big.jsonl")).toMatchObject({
      action: { kind: "copyPath", path: "/Users/me/chats/big.jsonl" },
      reason: expect.stringMatching(/start a new session/i),
    });
    expect(byHeading.get("~/chats/plans:old.jsonl")).toMatchObject({
      action: { kind: "copyPath", path: "/Users/me/chats/plans:old.jsonl" },
    });
    expect(byHeading.get("skills/writing")).toMatchObject({
      action: { kind: "rescanProject", projectId: "one" },
      reason: expect.stringMatching(/replace the symbolic link/i),
    });
    expect(byHeading.get("~/chats/corrupt.jsonl")).toMatchObject({
      action: { kind: "rescanProject", projectId: "one" },
      label: "Retry",
    });
    expect(byHeading.get("metadata:/not-a-scan-path")).toMatchObject({
      action: null,
      reason: expect.stringMatching(/supported format/),
    });
  });

  test("a failed setup project is a workspace row that retries with sync, and a paused setup has no row", () => {
    const setup = (step: string, failed = false) =>
      ({
        step,
        selected: ["/a", "/b", "/c"],
        projects: [
          { path: "/a", name: "Research", status: "synced" },
          { path: "/b", name: "Notes", status: "synced" },
          failed
            ? {
                path: "/c",
                name: "Site",
                status: "error",
                error: "Folder unavailable",
              }
            : { path: "/c", name: "Site", status: "pending" },
          { path: "/d", name: "Other", status: "error", error: "Unselected" },
        ],
      }) as unknown as NonNullable<Snapshot["onboarding"]>["setup"];
    const failed = panel(
      {
        onboarding: {
          setup: setup("sync-error", true),
        } as Snapshot["onboarding"],
      },
      [],
      {
        actionError: { title: "Couldn’t save change", error: "No permission" },
      },
    );
    expect(
      rows(failed).map((row) => [row.heading, row.reason, row.label]),
    ).toEqual([
      ["Couldn’t save change", "No permission", "Dismiss"],
      ["Site", "Setup failed · Folder unavailable", "Retry"],
    ]);
    expect(failed.needsYou[0].projectId).toBeNull();
    expect(rows(failed)[1].action).toEqual({ kind: "syncNow" });
    for (const step of ["offline", "sync-error", "syncing", "retrying"])
      expect(
        rows(
          panel({
            onboarding: { setup: setup(step) } as Snapshot["onboarding"],
          }),
        ),
      ).toEqual([]);
  });

  test("View details leads with the failed command even when a foreign upload has the same error", () => {
    const error = "503: Service unavailable";
    const result = panel(
      {
        ...conflicted,
        outbox: [{ id: "q", project: "two", title: "Writing guide", error }],
      },
      [],
      { actionError: { title: "Couldn’t retry uploads", error } },
    );
    expect(result.defaultTab).toBe("needsYou");
    expect(result.needsYou.map((group) => group.projectId)).toEqual([
      null,
      "one",
      "two",
    ]);
    expect(rows(result).map((row) => [row.kind, row.reason])).toEqual([
      ["actionError", error],
      ["conflict", "Edited here and in the team copy"],
      ["uploadFailed", `Upload failed · ${error}`],
    ]);
  });

  test("old queued errors show the new desktop wording without changing pending uploads", () => {
    const error =
      "409: Queued instruction is now ignored or excluded; review its source in Orka before retrying. Original queued bytes and request ID preserved";
    const entry = { id: "q", project: "two", title: "Writing guide", error };
    const result = panel({ ...conflicted, outbox: [entry] });
    const rejected = rows(result).find((row) => row.kind === "uploadRejected");
    expect(rejected?.reason).toContain("review its source in the desktop app");
    expect(entry.error).toBe(error);
  });

  test("a failed action already shown in Now is not repeated", () => {
    const result = panel(
      { sync: { online: false, error: "503: down", reason: "service" } },
      [],
      { actionError: { title: "Couldn’t request sync", error: "503: down" } },
    );
    expect(rows(result)).toEqual([]);
  });
});

describe("Up next", () => {
  test("pills follow queue state, and waiting-on-team rows come from every project", () => {
    const waiting: ReviewRequest = {
      id: "mine",
      projectId: "two",
      resourceId: "guide",
      title: "Team guide",
      author: "me",
      type: "change",
      status: "pending",
      canReview: false,
      unread: false,
      createdAt: minutes(-10),
      baseRevision: 1,
      policyRevision: 1,
      previewHash: "hash",
    };
    const result = panel(
      {
        reviewRequests: [
          waiting,
          { ...waiting, id: "also-mine", projectId: "one" },
        ],
      },
      [
        entry("one"),
        entry("two", { state: "scheduled", notBefore: minutes(5) }),
      ],
    );
    expect(
      result.upNext.map((row) => [row.name, row.pill, row.tone, row.cancel]),
    ).toEqual([
      ["Product", "Queued", "neutral", "one"],
      ["Docs", "Starts in 5 min", "blue", "two"],
      ["Team guide", "Waiting on team", "neutral", undefined],
      ["Docs · Team guide", "Waiting on team", "neutral", undefined],
    ]);
    expect(result.defaultTab).toBe("upNext");
  });

  test("an Only me skill held for its scripts is a note, not something that needs you", () => {
    const result = panel({
      onlyMeHeld: [
        {
          projectId: "one",
          id: "deploy-id",
          title: "deploy",
          installed: false,
        },
        { projectId: "two", id: "notes-id", title: "notes", installed: true },
        { projectId: "gone", id: "old-id", title: "old", installed: false },
      ],
    });
    expect(result.needsYouCount).toBe(0);
    expect(result.chip.count).toBe(0);
    expect(
      result.upNext.map((row) => [row.name, row.pill, row.tone, row.note]),
    ).toEqual([
      [
        "deploy",
        "Not installed",
        "neutral",
        "This Only me skill has scripts, so Thencee doesn’t install it on this Mac.",
      ],
      [
        "Docs · notes",
        "Earlier version",
        "neutral",
        "The new version of this Only me skill has scripts, so Thencee keeps the earlier version on this Mac.",
      ],
    ]);
    expect(result.upNext.map((row) => row.title)).toEqual([
      undefined,
      undefined,
    ]);
  });

  test("a stopping project shown outside the Now block cannot be cancelled again", () => {
    const result = panel(
      { sync: { online: false, error: "503", reason: "service" } },
      [entry("one", { state: "running", cancelRequested: true })],
    );
    expect(result.upNext[0]).toMatchObject({
      pill: "Stopping…",
      cancel: undefined,
    });
  });
});

describe("Recent", () => {
  const decidedAt = minutes(-5);
  const receipt = (
    id: string,
    outcome: string,
    reason: string | null = null,
    extra: Partial<SyncReceipt> = {},
  ): SyncReceipt => ({
    id,
    projectId: "one",
    resourceId: id,
    kind: "memory",
    outcome: outcome as SyncReceipt["outcome"],
    reason,
    decidedAt,
    ...extra,
  });

  test("a service that doesn't record receipts adds nothing", () => {
    for (const receipts of [undefined, null]) {
      const idle = panel({ receipts });
      expect(idle.recent).toBeNull();
      expect(idle.tabs).toEqual([]);
      expect(panel({ ...conflicted, receipts }).tabs).toEqual([
        "needsYou",
        "upNext",
      ]);
    }
  });

  test("each upload reads as what became of it", () => {
    const receipts = [
      receipt("kept", "kept"),
      receipt("merged", "merged"),
      receipt("review", "held", "review"),
      receipt("memory-hold", "held", "memory_hold"),
      receipt("conflict", "held", "conflict", { kind: "session" }),
      receipt("unchanged", "dropped", "unchanged"),
      receipt("superseded", "dropped", "superseded"),
      receipt("rejected-in-review", "dropped", "rejected_in_review"),
      receipt("stale-in-review", "dropped", "stale_in_review"),
      receipt("credential", "rejected", "credential_detected"),
      receipt("skill-merge", "rejected", "skill_merge_conflict", {
        kind: "skill",
      }),
      receipt("forbidden", "rejected", "upload_forbidden"),
      receipt("consumer", "rejected", "knowledge_role_consumer"),
      receipt("refused-conflict", "rejected", "upload_conflict"),
      receipt("deleted", "rejected", "project_deleted"),
      receipt("retries", "rejected", "intake_retries_exhausted"),
      receipt("invalid", "rejected", "invalid_upload"),
      receipt("held-later", "held", "a_later_reason"),
      receipt("dropped-later", "dropped", "a_later_reason"),
      receipt("queued", "queued"),
    ];
    expect(
      panel({ receipts }).recent?.map((row) => [row.key, row.reason]),
    ).toEqual([
      ["receipt:kept", "Kept"],
      ["receipt:merged", "Merged with a teammate’s edit"],
      ["receipt:review", "Waiting on team"],
      ["receipt:memory-hold", "Memory edit saved separately"],
      ["receipt:conflict", "Changed elsewhere first"],
      ["receipt:unchanged", "Already up to date"],
      ["receipt:superseded", "Another version kept"],
      ["receipt:rejected-in-review", "Rejected in review"],
      ["receipt:stale-in-review", "Changed during review"],
      ["receipt:credential", "Refused: contains a secret"],
      ["receipt:skill-merge", "Couldn’t merge with a teammate’s edit"],
      ["receipt:forbidden", "Refused: no permission"],
      ["receipt:consumer", "Refused: no permission"],
      ["receipt:refused-conflict", "Conflicted with the team copy"],
      ["receipt:deleted", "Project was deleted"],
      ["receipt:retries", "Upload failed after retries"],
      ["receipt:invalid", "Upload refused"],
      ["receipt:held-later", "On hold"],
      ["receipt:dropped-later", "Not stored"],
    ]);
  });

  test("a suggestion waiting for review reads the same in Up next and Recent", () => {
    const result = panel({
      reviewRequests: [
        {
          id: "request",
          projectId: "one",
          resourceId: "guide",
          title: "Team guide",
          author: "me",
          type: "change",
          status: "pending",
          canReview: false,
          unread: false,
          createdAt: minutes(-10),
          baseRevision: 1,
          policyRevision: 1,
          previewHash: "hash",
        },
      ],
      receipts: [
        receipt("suggested", "held", "review", { resourceId: "guide" }),
      ],
    });
    expect(result.upNext.map(({ pill }) => pill)).toEqual(["Waiting on team"]);
    expect(result.recent?.map(({ reason }) => reason)).toEqual([
      "Waiting on team",
    ]);
  });

  test("rows name the item, its project when it's another one, or its kind", () => {
    const draft: LocalDraft = {
      id: "draft",
      projectId: "two",
      resource: resource("drafted", "two", "plan", "Launch plan"),
      status: "local",
      createdAt: minutes(-30),
    };
    const result = panel({
      resources: [resource("guide", "one", "memory", "Release notes")],
      outbox: [
        {
          id: "upload",
          project: "one",
          resourceId: "refused",
          title: "Deploy keys",
          error: "422: This item contains a GitHub token.",
        },
      ],
      drafts: [draft],
      receipts: [
        receipt("first", "kept", null, { resourceId: "guide" }),
        receipt("second", "rejected", "credential_detected", {
          resourceId: "refused",
        }),
        receipt("third", "kept", null, {
          projectId: "two",
          resourceId: "drafted",
          kind: "plan",
        }),
        receipt("fourth", "kept", null, { kind: "session" }),
        receipt("hidden", "kept", null, { projectId: "gone" }),
      ],
    });
    expect(result.recent?.map((row) => [row.heading, row.action])).toEqual([
      ["Release notes", null],
      ["Deploy keys", null],
      ["Docs · Launch plan", null],
      ["Session", null],
    ]);
  });

  test("a refused skill merge is a choice only while Needs you lists the skill", () => {
    const guide = resource("guide", "one", "skill", "Writing guide");
    const refused = receipt("refused", "rejected", "skill_merge_conflict", {
      resourceId: "guide",
      kind: "skill",
    });
    const refusal = panel({
      resources: [guide],
      outbox: [
        {
          id: "upload",
          project: "one",
          resourceId: "guide",
          error:
            "409: Skill files changed in both versions; review the overlapping changes",
        },
      ],
      receipts: [refused],
    });
    const [needs] = rows(refusal);
    expect(needs).toMatchObject({
      kind: "uploadRejected",
      label: "View",
      action: { kind: "open", projectId: "one", resourceId: "guide" },
    });
    expect(refusal.recent).toEqual([
      {
        key: "receipt:refused",
        heading: "Writing guide",
        reason: "Needs your choice",
        decidedAt,
        label: "View",
        accessibleLabel: "View Writing guide",
        action: needs.action,
      },
    ]);

    const later = panel({
      resources: [guide],
      receipts: [
        receipt("later", "kept", null, { resourceId: "guide", kind: "skill" }),
        refused,
      ],
    });
    expect(later.needsYouCount).toBe(0);
    expect(later.recent).toEqual([
      {
        key: "receipt:later",
        heading: "Writing guide",
        reason: "Kept",
        decidedAt,
        action: null,
      },
      {
        key: "receipt:refused",
        heading: "Writing guide",
        reason: "Couldn’t merge with a teammate’s edit",
        decidedAt,
        action: null,
      },
    ]);
  });

  test("a choice borrows only a button that resolves it", () => {
    const result = panel({
      resources: [
        resource("session", "one", "session", "Implementation session"),
      ],
      outbox: [
        {
          id: "upload",
          project: "one",
          resourceId: "session",
          error: "503: Service unavailable",
        },
      ],
      receipts: [
        receipt("held", "held", "conflict", {
          resourceId: "session",
          kind: "session",
        }),
      ],
    });
    expect(rows(result).map(({ kind, label }) => [kind, label])).toEqual([
      ["uploadFailed", "Retry project uploads"],
    ]);
    expect(result.recent).toEqual([
      {
        key: "receipt:held",
        heading: "Implementation session",
        reason: "Changed elsewhere first",
        decidedAt,
        action: null,
      },
    ]);
  });

  test("an Only me skill lends Recent no row and no button", () => {
    const failed = "Thencee couldn’t install this Only me skill on this Mac.";
    const result = panel({
      onlyMeHeld: [
        { projectId: "one", id: "deploy-id", title: "deploy", installed: true },
      ],
      errors: [{ source: "one:only-me-skill:tools-id:tools", error: failed }],
      receipts: [
        receipt("refused", "rejected", "skill_merge_conflict", {
          resourceId: "deploy-id",
          kind: "skill",
        }),
        receipt("held", "held", "conflict", {
          resourceId: "tools-id",
          kind: "skill",
        }),
      ],
    });
    expect(result.needsYouCount).toBe(1);
    expect(rows(result).map((row) => [row.kind, row.action])).toEqual([
      ["onlyMeSkill", null],
    ]);
    expect(result.upNext.map((row) => row.key)).toEqual([
      "only-me:one:deploy-id",
    ]);
    expect(result.recent?.map((row) => [row.key, row.action])).toEqual([
      ["receipt:refused", null],
      ["receipt:held", null],
    ]);
  });

  test("a choice opens the skill's local review or the session's conflict", () => {
    const result = panel({
      ...conflicted,
      resources: [
        ...conflicted.resources!,
        resource("guide", "two", "skill", "Writing guide"),
      ],
      bindings: [
        {
          resourceId: "guide",
          projectId: "two",
          installationState: "locally_modified",
          skillReviewFingerprint: "both-changed",
        },
      ],
      receipts: [
        receipt("skill", "rejected", "skill_merge_conflict", {
          projectId: "two",
          resourceId: "guide",
          kind: "skill",
        }),
        receipt("session", "held", "conflict", {
          resourceId: "session",
          kind: "session",
        }),
        receipt("settled", "held", "conflict", {
          resourceId: "settled",
          kind: "skill",
        }),
      ],
    });
    const [skill, session, settled] = result.recent!;
    const needs = (kind: string) =>
      rows(result).find((row) => row.kind === kind)?.action;
    expect(needs("skillCopies")).toMatchObject({
      kind: "review",
      projectId: "two",
    });
    expect(skill).toMatchObject({
      heading: "Docs · Writing guide",
      label: "Review",
      accessibleLabel: "Review Writing guide in Docs",
      action: needs("skillCopies"),
    });
    expect(session).toMatchObject({
      heading: "Implementation session",
      label: "Resolve",
      accessibleLabel: "Resolve Implementation session",
      action: needs("conflict"),
    });
    expect(settled).toEqual({
      key: "receipt:settled",
      heading: "Skill",
      reason: "Changed elsewhere first",
      decidedAt,
      action: null,
    });
    // Receipts repeat what Needs you already counts.
    expect(result.needsYouCount).toBe(2);

    const grouped = panel({
      ...recoverySessions(["a", "b"], "two"),
      receipts: [
        receipt("held", "held", "conflict", {
          projectId: "two",
          resourceId: "a",
          kind: "session",
        }),
      ],
    });
    expect(grouped.recent).toEqual([
      {
        key: "receipt:held",
        heading: "Docs · a",
        reason: "Needs your choice",
        decidedAt,
        label: "View",
        accessibleLabel: "View a in Docs",
        action: { kind: "open", projectId: "two", resourceId: "a" },
      },
    ]);
  });

  test("Recent joins the lists and opens first only when nothing else is there", () => {
    const receipts = [receipt("kept", "kept")];
    const idle = panel({ receipts });
    expect(idle.tabs).toEqual(["needsYou", "upNext", "recent"]);
    expect(idle.defaultTab).toBe("recent");
    expect(idle.chip).toMatchObject({ label: "Up to date", count: 0 });
    expect(panel({ receipts: [] }).tabs).toEqual([]);
    const empty = panel({ ...conflicted, receipts: [] });
    expect(empty.tabs).toEqual(["needsYou", "upNext", "recent"]);
    expect(empty.recent).toEqual([]);
    expect(panel({ ...conflicted, receipts }).defaultTab).toBe("needsYou");
    expect(panel({ receipts }, [entry("two")]).defaultTab).toBe("upNext");
    const off = panel({ receipts, daemon: { running: false } });
    expect(off.tabs).toEqual(["needsYou", "recent"]);
    expect(off.defaultTab).toBe("recent");
    const signedOut = panel({ receipts, user: null });
    expect(signedOut.recent).toBeNull();
    expect(signedOut.tabs).toEqual([]);
  });

  test("a held Only me skill never chooses where the menu opens", () => {
    const onlyMeHeld = [
      { projectId: "one", id: "deploy-id", title: "deploy", installed: false },
    ];
    const receipts = [receipt("kept", "kept")];
    expect(panel({ receipts, onlyMeHeld }).defaultTab).toBe("recent");
    const quiet = panel({ onlyMeHeld });
    expect(quiet.tabs).toEqual(["needsYou", "upNext"]);
    expect(quiet.defaultTab).toBe("needsYou");
    expect(panel({ receipts, onlyMeHeld }, [entry("two")]).defaultTab).toBe(
      "upNext",
    );
  });
});

test("queue and last-sync wording", () => {
  expect(
    queueStateLabel(
      entry("one", { state: "waiting", notBefore: minutes(3) }),
      now,
    ),
  ).toBe("Retry in 3 min");
  expect(
    queueStateLabel(
      entry("one", { state: "waiting", notBefore: minutes(150) }),
      now,
    ),
  ).toBe("Retry in 3 hr");
  expect(queueStateLabel(entry("one", { state: "waiting" }), now)).toBe(
    "Retry soon",
  );
  expect(lastSyncLabel(minutes(-5), now)).toBe("Synced 5 min ago");
  expect(lastSyncLabel(undefined, now)).toBe("Not synced yet");
});
