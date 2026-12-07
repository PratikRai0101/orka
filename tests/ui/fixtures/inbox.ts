import type { Page } from "@playwright/test";
import type {
  InboxDetail,
  InboxStatus,
} from "../../../apps/mac/src/components/inbox/use-inbox.js";
import type { Snapshot } from "../../../apps/mac/src/types.js";

type Scene = "populated" | "empty" | "error" | "loading" | "unsupported";
export const firstTeam = "a0000000-0000-4000-8000-000000000000";
export const secondTeam = "b0000000-0000-4000-8000-000000000000";
export interface InboxFixture {
  inboxState: {
    calls: {
      action: string;
      accountId: string;
      serviceOrigin: string;
      input: Record<string, unknown>;
    }[];
    items: InboxDetail[];
  };
}

export async function inboxFixture(
  page: Page,
  options: {
    scene?: Scene;
    failSendOnce?: boolean;
    conflict?: boolean;
    legacyDetails?: boolean;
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
        ...(!options.legacyDetails && {
          metadata: projectId ? { projectId, projectName } : {},
        }),
      });
      const projects = state.projects.map(({ id, name }) => ({ id, name }));
      const inboxState: InboxFixture["inboxState"] = {
        calls: [],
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
      let sendResponseLost = options.failSendOnce;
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
              };
            }
            const found = inboxState.items.find((item) => item.id === input.id);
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
            if (action === "read") return { ...found };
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
              found.status =
                input.action === "claim"
                  ? "claimed"
                  : input.action === "release"
                    ? "open"
                    : "done";
              found.claimedByYou = found.status !== "open";
              found.claimedByName = found.claimedByYou ? "You" : null;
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
