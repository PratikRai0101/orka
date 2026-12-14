import {
  accountOrServiceChanged,
  serviceMessage,
  serviceStatus,
} from "../sync/sync-issues.js";

export type RevertKind =
  "instructions" | "memory" | "plan" | "session" | "skill";
export type RevertOperation =
  "remove_creation" | "restore_deletion" | "restore_revision";
export type SkipReason =
  | "unavailable"
  | "edited_since"
  | "policy_changed"
  | "open_conflict"
  | "history_unavailable"
  | "already_reverted";

export interface RevertConnection {
  connectionId: string;
  authorId: string;
  revoked: boolean;
  client?: string;
}

export interface RevertItem {
  resourceId: string;
  status: "eligible" | "skipped" | "reverted";
  reason?: SkipReason;
  kind?: RevertKind;
  title?: string;
  expectedRevision?: number;
  targetRevision?: number;
  operation?: RevertOperation;
  revision?: number;
}

export interface RevertTarget {
  projectId: string;
  connectionId: string;
}

export interface ReviewChange extends RevertItem, RevertTarget {
  key: string;
}

export interface RevertBatch extends RevertTarget {
  requestId: string;
  items: { resourceId: string; expectedRevision: number }[];
}

export type RevertCall = <T>(input: Record<string, unknown>) => Promise<T>;

export const REVIEW_LIMIT = 500;
export const APPLY_LIMIT = 100;
export const CHECK_LIMIT = 10_000;
const PROJECTS_LISTED_AT_ONCE = 4;

export const kindNames: Record<RevertKind, string> = {
  instructions: "Instructions",
  memory: "Memory",
  plan: "Plan",
  session: "Session",
  skill: "Skill",
};

const reasons: Record<SkipReason, string> = {
  unavailable: "This item is no longer available",
  edited_since: "Edited since this change",
  policy_changed: "The current project policy does not allow this revert",
  open_conflict: "Resolve the open conflict before reverting",
  history_unavailable: "The earlier version is unavailable",
  already_reverted: "This change was already reverted",
};

export function changeDetail(item: RevertItem) {
  if (item.status === "reverted") return "Reverted";
  if (item.status === "skipped")
    return (
      (item.reason && reasons[item.reason]) ||
      "This change could not be reverted"
    );
  if (item.operation === "remove_creation") return "Remove the created item";
  if (item.operation === "restore_deletion") return "Restore the deleted item";
  if (item.operation === "restore_revision" && item.targetRevision)
    return `Restore revision ${item.targetRevision}`;
  return "Restore the prior version";
}

export const connectionName = (connection: { client?: string }) =>
  connection.client?.trim() || "Connection";

export const changeTitle = (item: RevertItem) =>
  item.title?.trim() ||
  (item.reason === "unavailable" ? "Unavailable item" : "Untitled item");

const numbers = new Intl.NumberFormat("en");
export const formatCount = (count: number) => numbers.format(count);

export const countLabel = (count: number, singular: string, plural: string) =>
  `${formatCount(count)} ${count === 1 ? singular : plural}`;

export const changeKey = (target: RevertTarget, resourceId: string) =>
  `${target.projectId}/${target.connectionId}/${resourceId.toLowerCase()}`;

function invalid(what: string): never {
  throw new Error(`The service returned an invalid ${what}.`);
}

const refused = (error: unknown) => {
  const status = serviceStatus(error);
  return status === 403 || status === 404;
};

export async function listConnections(call: RevertCall, projectId: string) {
  const connections: RevertConnection[] = [];
  const followed = new Set<string>();
  let after: string | null = null;
  do {
    const result: {
      connections?: RevertConnection[];
      nextAfterConnectionId?: string | null;
    } = await call({
      action: "list",
      projectId,
      ...(after && { afterConnectionId: after }),
    });
    if (!Array.isArray(result?.connections)) invalid("connection list");
    connections.push(...result.connections);
    if (after) followed.add(after);
    after = result.nextAfterConnectionId ?? null;
    if (after !== null && followed.has(after)) invalid("connection list");
  } while (after);
  return connections;
}

interface ReviewRead {
  target: RevertTarget;
  after: string | null;
  followed: ReadonlySet<string>;
  done: boolean;
  refusal?: unknown;
}

export interface ReviewWalk {
  reads: readonly ReviewRead[];
}

export interface Review {
  changes: ReviewChange[];
  more: boolean;
  unchecked: boolean;
  continued: boolean;
  refused: { projectId: string; problem: string }[];
  walk: ReviewWalk;
}

const CHECK_PAGES = CHECK_LIMIT / 100;

export const startReview = (targets: RevertTarget[]): ReviewWalk => ({
  reads: targets.map((target) => ({
    target,
    after: null,
    followed: new Set<string>(),
    done: false,
  })),
});

function stopIfAborted(signal?: AbortSignal) {
  if (signal?.aborted)
    throw signal.reason ?? new DOMException("Review stopped", "AbortError");
}

const eligibleCount = (changes: ReviewChange[]) =>
  changes.filter((change) => change.status === "eligible").length;

/**
 * Continues every connection where the walk stopped, and never rereads what
 * it passed. The dialog's own reverts only turn changes it listed into skips.
 * Anything else that changes before that point meanwhile, such as a new item,
 * whose ID is random, or an item that can be reverted again, shows only when
 * the review opens again, and the dialog says so.
 */
export async function continueReview(
  call: RevertCall,
  walk: ReviewWalk,
  previous: Review | null = null,
  signal?: AbortSignal,
): Promise<Review> {
  const reads = walk.reads.map((read) => ({
    ...read,
    followed: new Set(read.followed),
    pages: 0,
    found: [] as ReviewChange[],
  }));
  let kept = previous ? [...previous.changes] : [];
  const changes = () => [...kept, ...reads.flatMap((read) => read.found)];
  let eligible = eligibleCount(kept);
  const finish = (more: boolean): Review => {
    const refusals = reads.filter((read) => read.done && read.refusal);
    if (refusals.length === reads.length) throw refusals[0].refusal;
    const refused = new Map(
      refusals.map((read) => [
        read.target.projectId,
        revertProblem(read.refusal),
      ]),
    );
    return {
      changes: changes(),
      more,
      unchecked: !more && reads.some((read) => !read.done),
      continued: walk.reads.some((read) => read.done || read.after !== null),
      refused: [...refused].map(([projectId, problem]) => ({
        projectId,
        problem,
      })),
      walk: {
        reads: reads.map(({ pages: _pages, found: _found, ...read }) => read),
      },
    };
  };
  let open = reads.filter((read) => !read.done);
  while (open.length) {
    for (const read of open) {
      stopIfAborted(signal);
      if (read.after !== null && read.followed.has(read.after))
        invalid("preview");
      let result: {
        items?: RevertItem[];
        nextAfterResourceId?: string | null;
      };
      try {
        result = await call({
          action: "preview",
          ...read.target,
          ...(read.after && { afterResourceId: read.after }),
        });
      } catch (error) {
        stopIfAborted(signal);
        if (!refused(error)) throw error;
        read.refusal = error;
        read.done = true;
        read.found = [];
        kept = kept.filter(
          (change) =>
            change.projectId !== read.target.projectId ||
            change.connectionId !== read.target.connectionId,
        );
        eligible = eligibleCount(changes());
        continue;
      }
      stopIfAborted(signal);
      if (!Array.isArray(result?.items)) invalid("preview");
      if (read.after !== null) read.followed.add(read.after);
      read.pages++;
      const next = result.nextAfterResourceId ?? null;
      for (const [position, item] of result.items.entries()) {
        read.found.push({
          ...item,
          ...read.target,
          key: changeKey(read.target, item.resourceId),
        });
        if (item.status === "eligible" && ++eligible === REVIEW_LIMIT) {
          const last = position === result.items.length - 1;
          read.after = last ? next : item.resourceId;
          read.done = last && next === null;
          return finish(reads.some((other) => !other.done));
        }
      }
      read.after = next;
      read.done = next === null;
    }
    open = open.filter((read) => !read.done && read.pages < CHECK_PAGES);
  }
  return finish(false);
}

export const loadReview = (
  call: RevertCall,
  targets: RevertTarget[],
  signal?: AbortSignal,
) => continueReview(call, startReview(targets), null, signal);

export function skipGroups(changes: ReviewChange[]) {
  const groups = new Map<string, ReviewChange[]>();
  for (const change of changes) {
    if (change.status === "eligible") continue;
    const detail = changeDetail(change);
    const group = groups.get(detail);
    if (group) group.push(change);
    else groups.set(detail, [change]);
  }
  return [...groups].map(([detail, skipped]) => ({ detail, skipped }));
}

export function revertBatches(
  changes: ReviewChange[],
  createId: () => string,
): RevertBatch[] {
  const batches: RevertBatch[] = [];
  const open = new Map<string, RevertBatch>();
  for (const change of changes) {
    if (change.status !== "eligible" || !change.expectedRevision) continue;
    const scope = `${change.projectId}/${change.connectionId}`;
    let batch = open.get(scope);
    if (!batch || batch.items.length === APPLY_LIMIT) {
      batch = {
        projectId: change.projectId,
        connectionId: change.connectionId,
        requestId: createId(),
        items: [],
      };
      open.set(scope, batch);
      batches.push(batch);
    }
    batch.items.push({
      resourceId: change.resourceId,
      expectedRevision: change.expectedRevision,
    });
  }
  return batches;
}

export async function applyBatch(call: RevertCall, batch: RevertBatch) {
  const result: { items?: RevertItem[] } = await call({
    action: "apply",
    ...batch,
  });
  if (!Array.isArray(result?.items)) invalid("revert result");
  return result.items;
}

export function revertEffects(changes: ReviewChange[]) {
  const count = (operation: RevertOperation) =>
    changes.filter((change) => change.operation === operation).length;
  const removed = count("remove_creation");
  const restored = count("restore_deletion");
  const earlier = changes.length - removed - restored;
  return [
    earlier &&
      `${countLabel(earlier, "item goes", "items go")} back to an earlier version`,
    removed &&
      `${countLabel(removed, "item", "items")} the connection created ${removed === 1 ? "is" : "are"} removed`,
    restored &&
      `${countLabel(restored, "deleted item is", "deleted items are")} restored`,
  ].filter((line): line is string => Boolean(line));
}

export function outcomeSummary(items: RevertItem[]) {
  const reverted = items.filter((item) => item.status === "reverted").length;
  return `${reverted} reverted · ${items.length - reverted} skipped`;
}

export const revertProblem = (error: unknown) =>
  serviceMessage(error)
    .replace(/^[a-z]+(?:_[a-z]+)+:\s*/, "")
    .replace(/[\s.]+$/, "") || "Unknown error";

export const revertRetryable = (error: unknown) =>
  !refused(error) && !accountOrServiceChanged(error);

export function applyFailure(error: unknown, finished: number, total: number) {
  const problem = revertProblem(error);
  if (revertRetryable(error))
    return `Couldn’t confirm the revert: ${problem}. Try again. Changes already reverted aren’t reverted twice.`;
  const left = finished
    ? ` It stopped with ${countLabel(total - finished, "change", "changes")} left.`
    : "";
  return refused(error)
    ? `You can no longer revert these changes: ${problem}.${left}`
    : `Couldn’t confirm the revert: ${problem}.${left}`;
}

export function ownConnections(
  lists: { projectId: string; connections: RevertConnection[] }[],
  user: string,
) {
  const own = new Map<
    string,
    RevertConnection & { projectIds: string[]; duplicateName: boolean }
  >();
  for (const { projectId, connections } of lists)
    for (const connection of connections) {
      if (connection.authorId.toLowerCase() !== user.toLowerCase()) continue;
      const entry = own.get(connection.connectionId) ?? {
        ...connection,
        projectIds: [],
        duplicateName: false,
      };
      entry.projectIds.push(projectId);
      entry.revoked ||= connection.revoked;
      own.set(connection.connectionId, entry);
    }
  const rows = [...own.values()];
  for (const row of rows)
    row.duplicateName = rows.some(
      (other) => other !== row && connectionName(other) === connectionName(row),
    );
  return rows.sort(
    (a, b) =>
      Number(a.revoked) - Number(b.revoked) ||
      connectionName(a).localeCompare(connectionName(b)) ||
      a.connectionId.localeCompare(b.connectionId),
  );
}

export async function listOwnConnections(
  call: RevertCall,
  projectIds: string[],
  user: string,
) {
  const lists: { projectId: string; connections: RevertConnection[] }[] = [];
  let next = 0;
  const worker = async () => {
    while (next < projectIds.length) {
      const index = next++;
      const projectId = projectIds[index];
      try {
        lists[index] = {
          projectId,
          connections: await listConnections(call, projectId),
        };
      } catch (error) {
        const status = serviceStatus(error);
        if (status !== 403 && status !== 404) throw error;
        lists[index] = { projectId, connections: [] };
      }
    }
  };
  await Promise.all(
    Array.from(
      { length: Math.min(PROJECTS_LISTED_AT_ONCE, projectIds.length) },
      worker,
    ),
  );
  return ownConnections(lists, user);
}

export function seatConnections(connections: RevertConnection[]) {
  const seats = new Map<string, RevertConnection[]>();
  for (const connection of connections)
    seats.set(connection.authorId, [
      ...(seats.get(connection.authorId) ?? []),
      connection,
    ]);
  return [...seats].map(([authorId, connections]) => ({
    authorId,
    connections,
  }));
}
