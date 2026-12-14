import type { Page } from "../support/test.js";

/** A change the synthetic service recorded for one connection. */
export interface RevertChange {
  resourceId: string;
  status: "eligible" | "skipped";
  kind: "instructions" | "memory" | "plan" | "session" | "skill";
  title: string;
  expectedRevision: number;
  reason?: string;
  targetRevision?: number;
  operation?: "remove_creation" | "restore_deletion" | "restore_revision";
  /** Why reverting skips it after the preview, as when someone edits it meanwhile. */
  applySkip?: string;
}

export interface RevertConnectionRow {
  connectionId: string;
  authorId: string;
  revoked: boolean;
  client?: string;
}

/**
 * A synthetic `POST /v2/connections/revert` behind the settings fixture. Like
 * the service, a Member sees only their own connections, and an exact retry
 * of a revert replays its saved result.
 */
export interface RevertService {
  /** Connections with recorded Team changes, by project. */
  connections: Record<string, RevertConnectionRow[]>;
  /** Changes by `${projectId}/${connectionId}`. */
  changes: Record<string, RevertChange[]>;
  listError?: string;
  /** One preview fails with this error: the first, or the next once set. */
  previewError?: string;
  /** Previews in this project are refused, as when the account lost access to it. */
  refusePreview?: string;
  /** Milliseconds each preview takes. */
  previewDelay?: number;
  /** Every revert fails with this error. */
  applyError?: string;
  /** Reverts after the first `after` fail with `error`, or only the next one with `once`. */
  failApply?: { after: number; error: string; once?: boolean };
  /** The service applies the first revert, but its answer is lost. */
  loseFirstApply?: boolean;
  /** Lists or previews never finish; reverts wait for `controls.release()`. */
  pending?: "list" | "preview" | "apply";
  /** Milliseconds each revert takes. */
  applyDelay?: number;
}

export const resourceId = (n: number) =>
  `0000000${n % 10}-0000-4000-8000-${String(n).padStart(12, "0")}`;
export const cursor = "c0ffee01-0000-4000-8000-000000000001";
export const claude = "c1a0de02-0000-4000-8000-000000000002";
export const deleted = "de1e7ed3-0000-4000-8000-000000000003";
export const jamieCursor = "0a41e004-0000-4000-8000-000000000004";

const change = (
  n: number,
  title: string,
  extra: Partial<RevertChange> = {},
): RevertChange => ({
  resourceId: resourceId(n),
  status: "eligible",
  kind: "memory",
  title,
  expectedRevision: 3,
  targetRevision: 2,
  operation: "restore_revision",
  ...extra,
});

/**
 * The Owner's Cursor connection changed Team items in Orka and Website.
 * Its Claude connection is revoked, and a third connection's row is gone.
 * Jamie, a Member, has a Cursor connection of their own in Orka.
 */
export function revertScene(extra: Partial<RevertService> = {}): RevertService {
  return {
    connections: {
      one: [
        {
          connectionId: cursor,
          authorId: "owner",
          revoked: false,
          client: "Cursor",
        },
        {
          connectionId: claude,
          authorId: "owner",
          revoked: true,
          client: "Claude",
        },
        { connectionId: deleted, authorId: "owner", revoked: true },
        {
          connectionId: jamieCursor,
          authorId: "member",
          revoked: false,
          client: "Cursor",
        },
      ],
      two: [
        {
          connectionId: cursor,
          authorId: "owner",
          revoked: false,
          client: "Cursor",
        },
      ],
    },
    changes: {
      [`one/${cursor}`]: [
        change(
          1,
          "Release checklist for the desktop app with a very long title that needs truncating in a compact window",
        ),
        change(2, "Onboarding plan", {
          kind: "plan",
          targetRevision: 0,
          operation: "remove_creation",
        }),
        change(3, "Deploy skill", {
          kind: "skill",
          operation: "restore_deletion",
          targetRevision: 4,
          expectedRevision: 5,
        }),
        change(4, "Pricing notes", { applySkip: "edited_since" }),
        // Another member edited it after the connection, so the connection's change stays.
        change(5, "Team conventions", {
          status: "skipped",
          kind: "instructions",
          reason: "edited_since",
          operation: undefined,
          targetRevision: undefined,
        }),
        change(6, "Launch retro", {
          status: "skipped",
          reason: "open_conflict",
          operation: undefined,
          targetRevision: undefined,
        }),
      ],
      [`two/${cursor}`]: [change(7, "Website copy")],
      [`one/${claude}`]: [change(8, "Session summary", { kind: "session" })],
      [`one/${deleted}`]: [
        change(9, "Old memory"),
        change(12, "Archived plan", {
          status: "skipped",
          kind: "plan",
          reason: "history_unavailable",
          operation: undefined,
          targetRevision: undefined,
        }),
      ],
      [`one/${jamieCursor}`]: [
        change(10, "Jamie’s draft plan", { kind: "plan" }),
        change(11, "Jamie’s memory", {
          targetRevision: 0,
          operation: "remove_creation",
        }),
      ],
    },
    ...extra,
  };
}

/** `count` changes that can all be reverted, for the review limit. */
export function manyChanges(count: number): RevertChange[] {
  return Array.from({ length: count }, (_, n) =>
    change(100 + n, `Imported memory ${n + 1}`),
  );
}

/** `count` changes the service skips because they were edited since. */
export function manySkips(count: number): RevertChange[] {
  return Array.from({ length: count }, (_, n) =>
    change(5_000 + n, `Edited memory ${n + 1}`, {
      status: "skipped",
      reason: "edited_since",
      operation: undefined,
      targetRevision: undefined,
    }),
  );
}

/** Installs the service before the settings fixture loads the app. */
export async function connectionRevertFixture(
  page: Page,
  service: RevertService,
) {
  await page.addInitScript((fixture: RevertService) => {
    const requests: Record<string, any>[] = [];
    const receipts = new Map<string, { body: string; payload: string }>();
    const reverted = new Set<string>();
    let previewFailed = false;
    let applyLost = false;
    let appliedCount = 0;
    let applyFailedOnce = false;
    const held: (() => void)[] = [];
    let released = false;
    const controls = {
      listError: fixture.listError ?? "",
      release: () => {
        released = true;
        held.splice(0).forEach((resume) => resume());
      },
    };
    const pageOf = <T>(items: T[], after: unknown, id: (item: T) => string) => {
      const start = after
        ? items.findIndex((item) => id(item) === after) + 1
        : 0;
      const slice = items.slice(start, start + 100);
      return {
        slice,
        next: start + 100 < items.length ? id(slice.at(-1)!) : null,
      };
    };
    Object.assign(window, {
      connectionReverts: {
        requests,
        controls,
        service: fixture,
        async handle(input: Record<string, any>) {
          requests.push(structuredClone(input));
          const state = (window as any).settingsState;
          const role = state.projects.find(
            (project: { id: string }) => project.id === input.projectId,
          )?.role;
          if (!role) throw "403: Not a project member";
          const visible = (connection: RevertConnectionRow) =>
            role !== "member" || connection.authorId === state.user;
          const never = () => new Promise<never>(() => {});
          if (input.action === "list") {
            if (fixture.pending === "list") return never();
            if (controls.listError) throw controls.listError;
            const { slice, next } = pageOf(
              (fixture.connections[input.projectId] ?? []).filter(visible),
              input.afterConnectionId,
              (connection) => connection.connectionId,
            );
            return { connections: slice, nextAfterConnectionId: next };
          }
          const connection = fixture.connections[input.projectId]?.find(
            (row) => row.connectionId === input.connectionId,
          );
          const key = `${input.projectId}/${input.connectionId}`;
          // A Member finds nothing on another member's connection.
          const changes =
            connection && visible(connection)
              ? (fixture.changes[key] ?? [])
              : [];
          if (input.action === "preview") {
            if (fixture.pending === "preview") return never();
            if (fixture.previewDelay)
              await new Promise((done) =>
                setTimeout(done, fixture.previewDelay),
              );
            if (input.projectId === fixture.refusePreview)
              throw "403: not_member: Project access denied";
            if (fixture.previewError && !previewFailed) {
              previewFailed = true;
              throw fixture.previewError;
            }
            // A reverted item's revert is the latest edit, which the service skips.
            const current = changes.map((change) => {
              if (reverted.has(`${key}/${change.resourceId}`))
                return {
                  resourceId: change.resourceId,
                  status: "skipped",
                  reason: "edited_since",
                  kind: change.kind,
                  title: change.title,
                  expectedRevision: change.expectedRevision + 1,
                };
              // The service doesn't know yet that it will skip this one.
              const item: Omit<RevertChange, "applySkip"> &
                Partial<RevertChange> = { ...change };
              delete item.applySkip;
              return item;
            });
            const { slice, next } = pageOf(
              current,
              input.afterResourceId,
              (item) => item.resourceId,
            );
            return { items: slice, nextAfterResourceId: next };
          }
          if (fixture.pending === "apply" && !released)
            await new Promise<void>((resume) => held.push(resume));
          await new Promise((done) =>
            setTimeout(done, fixture.applyDelay ?? 0),
          );
          if (fixture.applyError) throw fixture.applyError;
          const failing = fixture.failApply;
          if (
            failing &&
            appliedCount >= failing.after &&
            !(failing.once && applyFailedOnce)
          ) {
            applyFailedOnce = true;
            throw failing.error;
          }
          const body = JSON.stringify(input);
          const receipt = receipts.get(input.requestId);
          if (receipt) {
            if (receipt.body !== body)
              throw "409: Retry ID reused with different content";
            return JSON.parse(receipt.payload);
          }
          const result = {
            items: input.items.map(
              (selected: { resourceId: string; expectedRevision: number }) => {
                const item = changes.find(
                  (candidate) => candidate.resourceId === selected.resourceId,
                );
                const id = `${key}/${selected.resourceId}`;
                if (!item)
                  return {
                    resourceId: selected.resourceId,
                    status: "skipped",
                    reason: "unavailable",
                  };
                if (
                  reverted.has(id) ||
                  item.applySkip ||
                  item.expectedRevision !== selected.expectedRevision
                )
                  return {
                    resourceId: item.resourceId,
                    status: "skipped",
                    reason: item.applySkip ?? "edited_since",
                    kind: item.kind,
                    expectedRevision: item.expectedRevision,
                  };
                reverted.add(id);
                return {
                  resourceId: item.resourceId,
                  status: "reverted",
                  kind: item.kind,
                  expectedRevision: item.expectedRevision,
                  targetRevision: item.targetRevision,
                  operation: item.operation,
                  revision: item.expectedRevision + 1,
                };
              },
            ),
          };
          receipts.set(input.requestId, {
            body,
            payload: JSON.stringify(result),
          });
          appliedCount++;
          if (fixture.loseFirstApply && !applyLost) {
            applyLost = true;
            throw "The service didn’t answer";
          }
          return result;
        },
      },
    });
  }, service);
}

export const revertRequests = (page: Page) =>
  page.evaluate(
    () => (window as any).connectionReverts.requests as Record<string, any>[],
  );
