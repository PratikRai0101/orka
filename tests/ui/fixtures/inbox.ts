import type { Page } from "../support/test.js";
import type {
  InboxAssignableAgent,
  InboxDetail,
  InboxReply,
  InboxStatus,
} from "../../../apps/mac/src/components/inbox/use-inbox.js";
import type { Snapshot } from "../../../apps/mac/src/types.js";

type Scene = "populated" | "empty" | "error" | "loading" | "unsupported";
export const firstTeam = "a0000000-0000-4000-8000-000000000000";
export const secondTeam = "b0000000-0000-4000-8000-000000000000";
export const inboxAgents: InboxAssignableAgent[] = [
  {
    id: "a1000000-0000-4000-8000-000000000001",
    name: "Codex · a10000000000",
    createdAt: "2026-11-20T10:10:00Z",
  },
  {
    id: "a2000000-0000-4000-8000-000000000002",
    name: "Codex · a20000000000",
    createdAt: "2026-11-20T10:10:00Z",
  },
  {
    id: "a3000000-0000-4000-8000-000000000003",
    name: "Claude",
    createdAt: "2026-11-20T10:08:00Z",
  },
];
export interface InboxFixture {
  inboxState: {
    calls: {
      action: string;
      accountId: string;
      serviceOrigin: string;
      input: Record<string, unknown>;
    }[];
    items: InboxDetail[];
    replies: InboxReply[];
    assignableAgents?: InboxAssignableAgent[];
    readFailures: Partial<
      Record<"read" | "replies", "unavailable" | "request_failed">
    >;
    replyReadGate?: { wait: Promise<void>; release: () => void };
  };
}

export async function inboxFixture(
  page: Page,
  options: {
    scene?: Scene;
    failSendOnce?: boolean;
    conflict?: boolean;
    legacyDetails?: boolean;
    legacyThreads?: boolean;
    threadReplies?: number;
    replyPageSize?: number;
    replyRead?: "error" | "loading";
    failReplyOnce?: boolean;
    assignableAgents?: InboxAssignableAgent[];
  } = {},
) {
  await page.addInitScript(
    ({ options, firstTeam, secondTeam }) => {
      const state: Snapshot = {
        user: "account",
        config: { apiUrl: "https://inbox.example.test", syncMinutes: 15 },
        projects: [
          {
            id: firstTeam,
            name: "Studio",
            role: "owner",
            path: "/Projects/studio",
          },
          {
            id: secondTeam,
            name: "Research",
            role: "member",
            path: "/Projects/research",
          },
        ],
        resources: [],
        bindings: [],
        conflicts: [],
        activity: [],
        outbox: [],
        errors: [],
        sync: { online: true },
        daemon: null,
        devices: [],
        deviceId: "inbox-device",
        background: true,
      };
      const message = (
        id: string,
        projectId: string | null,
        projectName: string | null,
        title: string,
        body: string,
        authorName: string,
        createdAt: string,
        status: InboxStatus = "open",
      ): InboxDetail => ({
        id,
        projectId,
        projectName,
        title,
        body,
        authorName,
        createdAt,
        status,
        preview: body,
        claimedByName: status === "open" ? null : "Avery",
        claimedByYou: false,
        revision: 1,
        ...(!options.legacyThreads && {
          replyCount: 0,
          lastActivityAt: createdAt,
        }),
        ...(!options.legacyDetails && {
          metadata: projectId ? { projectId, projectName } : {},
        }),
      });
      const projects = state.projects.map(({ id, name }) => ({ id, name }));
      const inboxState: InboxFixture["inboxState"] = {
        calls: [],
        replies: [],
        assignableAgents: options.assignableAgents,
        readFailures: {},
        items:
          options.scene === "empty"
            ? []
            : [
                message(
                  "f0000000-0000-4000-8000-000000000001",
                  firstTeam,
                  "Studio",
                  "Review the onboarding copy",
                  "The new welcome screen is ready. Check the empty state and keyboard flow before the next review.",
                  "Avery Patel",
                  "2026-11-20T10:26:00Z",
                ),
                message(
                  "f0000000-0000-4000-8000-000000000002",
                  null,
                  null,
                  "Pick up the export investigation",
                  "Start with the failed export from the sample workspace. The notes are in the project folder.",
                  "You",
                  "2026-11-20T10:01:00Z",
                ),
                message(
                  "f0000000-0000-4000-8000-000000000003",
                  secondTeam,
                  "Research",
                  "Collect notes from the sync pilot",
                  "Summarize the feedback from the pilot and flag anything still waiting on a response.",
                  "Cameron Lee",
                  "2026-11-20T09:12:00Z",
                  "claimed",
                ),
                message(
                  "f0000000-0000-4000-8000-000000000004",
                  firstTeam,
                  "Studio",
                  "Verify the empty project state",
                  "Use the sample account with no connected repositories.",
                  "Avery Patel",
                  "2026-11-19T14:15:00Z",
                  "done",
                ),
              ],
      };
      const firstMessage = inboxState.items[0];
      if (firstMessage && options.threadReplies && !options.legacyThreads) {
        for (let index = 0; index < options.threadReplies; index++) {
          const createdAt = new Date(
            new Date(firstMessage.createdAt).getTime() + (index + 1) * 30_000,
          ).toISOString();
          inboxState.replies.unshift({
            id: `reply-${index + 1}`,
            messageId: firstMessage.id,
            body: `Onboarding follow-up ${index + 1}.`,
            authorName: index % 2 ? "Avery Patel" : "Cameron Lee",
            createdAt,
          });
        }
        firstMessage.replyCount = inboxState.replies.length;
        firstMessage.lastActivityAt = inboxState.replies[0]?.createdAt;
      }
      let sendResponseLost = options.failSendOnce;
      let replyResponseLost = options.failReplyOnce;
      let failLoadingReplies = options.replyRead === "error";
      let conflict = options.conflict;
      Object.assign(window, {
        inboxState,
        isTauri: true,
        __TAURI_INTERNALS__: {
          transformCallback: () => 1,
          unregisterCallback: () => {},
          invoke: async (
            name: string,
            args?: InboxFixture["inboxState"]["calls"][number],
          ) => {
            if (name === "snapshot") return state;
            if (name === "plugin:deep-link|get_current") return [];
            if (name !== "inbox_command" || !args) return null;
            inboxState.calls.push(args);
            const { action, input } = args;
            if (action === "list") {
              if (options.scene === "loading") return new Promise(() => {});
              if (options.scene === "error") throw { code: "request_failed" };
              if (options.scene === "unsupported")
                throw { code: "unsupported" };
              const items = inboxState.items
                .filter((item) => !input.status || item.status === input.status)
                .sort((left, right) =>
                  options.legacyThreads
                    ? 0
                    : (right.lastActivityAt ?? right.createdAt).localeCompare(
                        left.lastActivityAt ?? left.createdAt,
                      ),
                )
                .map((item) => ({
                  ...item,
                  body: undefined,
                  metadata: undefined,
                }));
              return {
                items,
                projects,
                nextCursor: null,
                privateAvailable: true,
                ...(!options.legacyDetails && { detailsSupported: true }),
                ...(!options.legacyThreads && { threadsSupported: true }),
              };
            }
            const messageId =
              action === "replies" || action === "reply"
                ? input.messageId
                : input.id;
            const found = inboxState.items.find(
              (item) => item.id === messageId,
            );
            if (action === "send") {
              const project = projects.find(({ id }) => id === input.projectId);
              const item =
                found ??
                message(
                  String(input.id),
                  project?.id ?? null,
                  project?.name ?? null,
                  String(input.title),
                  String(input.body),
                  "You",
                  "2026-11-20T10:30:00Z",
                );
              if (!found) {
                if (typeof input.author === "string")
                  item.author = input.author;
                if (input.metadata) {
                  item.metadata = {
                    ...(input.metadata as Record<string, unknown>),
                    ...item.metadata,
                  };
                }
                inboxState.items.unshift(item);
              }
              if (sendResponseLost) {
                sendResponseLost = false;
                throw { code: "request_failed" };
              }
              return item;
            }
            if (!found) throw { code: "unavailable" };
            if (action === "read" || action === "replies") {
              const failure = inboxState.readFailures[action];
              if (failure) throw { code: failure };
            }
            if (action === "read")
              return {
                ...found,
                ...(found.status === "open" &&
                  inboxState.assignableAgents && {
                    assignableAgents: inboxState.assignableAgents,
                  }),
              };
            if (action === "replies") {
              if (options.legacyThreads) throw { code: "unavailable" };
              if (options.replyRead === "loading") return new Promise(() => {});
              if (failLoadingReplies) {
                failLoadingReplies = false;
                throw { code: "request_failed" };
              }
              await inboxState.replyReadGate?.wait;
              const thread = inboxState.replies.filter(
                ({ messageId }) => messageId === found.id,
              );
              const start = input.cursor
                ? thread.findIndex(({ id }) => id === input.cursor) + 1
                : 0;
              const items = thread.slice(
                start,
                start + (options.replyPageSize ?? 2),
              );
              return {
                items,
                nextCursor:
                  start + items.length < thread.length
                    ? items.at(-1)?.id
                    : null,
              };
            }
            if (action === "reply") {
              if (options.legacyThreads) throw { code: "unavailable" };
              const body = String(input.body);
              const previous = inboxState.replies.find(
                ({ id }) => id === input.id,
              );
              if (previous) {
                if (previous.body !== body || previous.messageId !== found.id)
                  throw { code: "conflict" };
                return previous;
              }
              const reply = {
                id: String(input.id),
                messageId: found.id,
                body,
                authorName: "You",
                createdAt: "2026-11-20T10:32:00Z",
              };
              inboxState.replies.unshift(reply);
              found.replyCount = (found.replyCount ?? 0) + 1;
              found.lastActivityAt = reply.createdAt;
              if (replyResponseLost) {
                replyResponseLost = false;
                throw { code: "request_failed" };
              }
              return reply;
            }
            if (action === "update") {
              if (conflict) {
                conflict = false;
                found.status = "claimed";
                found.claimedByName = "Cameron Lee";
                found.revision += 1;
                throw { code: "conflict" };
              }
              if (input.expectedRevision !== found.revision)
                throw { code: "conflict" };
              const agent =
                input.action === "assign"
                  ? inboxState.assignableAgents?.find(
                      ({ id }) => id === input.agentConnectionId,
                    )
                  : undefined;
              if (input.action === "assign" && !agent)
                throw { code: "unavailable" };
              found.status =
                input.action === "claim" || agent
                  ? "claimed"
                  : input.action === "release"
                    ? "open"
                    : "done";
              found.claimedByYou = found.status !== "open";
              found.claimedByName = found.claimedByYou ? "You" : null;
              if (agent) found.assignedAgentName = agent.name;
              if (input.action === "release") delete found.assignedAgentName;
              found.revision += 1;
              return { ...found };
            }
            return null;
          },
        },
      });
    },
    { firstTeam, secondTeam, options },
  );
  await page.goto("/");
}
