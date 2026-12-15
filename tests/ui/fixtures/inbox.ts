import type { Page } from "../support/test.js";
import type {
  InboxAssignableAgent,
  InboxDetail,
  InboxImage,
  InboxImageUpload,
  InboxReply,
  InboxStatus,
} from "../../../apps/mac/src/components/inbox/use-inbox.js";
import type { Snapshot } from "../../../apps/mac/src/types.js";

type Scene = "populated" | "empty" | "error" | "loading" | "unsupported";
export const firstTeam = "a0000000-0000-4000-8000-000000000000";
export const secondTeam = "b0000000-0000-4000-8000-000000000000";
export const inboxChartPng =
  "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";
export const inboxChart: InboxImage = {
  id: "c0000000-0000-4000-8000-000000000001",
  name: "sample-chart.png",
  contentType: "image/png",
};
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
    imageData: Record<string, string>;
    assignableAgents?: InboxAssignableAgent[];
    readFailures: Partial<
      Record<"list" | "read" | "replies", "unavailable" | "request_failed">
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
    openPageSize?: number;
    replyRead?: "error" | "loading";
    failReplyOnce?: boolean;
    imagesSupported?: boolean;
    sampleImage?: boolean;
    imageRead?: "error" | "loading";
    assignableAgents?: InboxAssignableAgent[];
  } = {},
) {
  await page.addInitScript(
    ({ options, firstTeam, secondTeam, inboxChart, inboxChartPng }) => {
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
        imageData: {},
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
      if (firstMessage && options.sampleImage) {
        firstMessage.images = [inboxChart];
        inboxState.imageData[inboxChart.id] =
          `data:image/png;base64,${inboxChartPng}`;
      }
      function storeImages(input: Record<string, unknown>) {
        return (input.images as InboxImageUpload[] | undefined)?.map(
          ({ name, contentType, data }) => {
            const id = crypto.randomUUID();
            inboxState.imageData[id] = `data:${contentType};base64,${data}`;
            return { id, name, contentType };
          },
        );
      }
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
              if (inboxState.readFailures.list)
                throw { code: inboxState.readFailures.list };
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
                  images: undefined,
                }));
              const limit = input.status === "open" && options.openPageSize;
              const start = Number(input.cursor ?? 0);
              const end = limit ? start + limit : items.length;
              return {
                items: items.slice(start, end),
                projects,
                nextCursor: end < items.length ? String(end) : null,
                privateAvailable: true,
                ...(!options.legacyDetails && { detailsSupported: true }),
                ...(!options.legacyThreads && { threadsSupported: true }),
                ...(options.imagesSupported && { imagesSupported: true }),
              };
            }
            const messageId =
              action === "replies" || action === "reply" || action === "image"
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
                const images = storeImages(input);
                if (images) item.images = images;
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
            if (action === "image") {
              const id = String(input.imageId);
              const attachments = [
                ...(found.images ?? []),
                ...inboxState.replies
                  .filter((reply) => reply.messageId === found.id)
                  .flatMap((reply) => reply.images ?? []),
              ];
              if (!attachments.some((image) => image.id === id))
                throw { code: "unavailable" };
              if (options.imageRead === "error")
                throw { code: "request_failed" };
              if (options.imageRead === "loading") return new Promise(() => {});
              return inboxState.imageData[id];
            }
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
                images: storeImages(input),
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
    { firstTeam, secondTeam, options, inboxChart, inboxChartPng },
  );
  await page.goto("/");
}
