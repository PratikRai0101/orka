import {
  skipToken,
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { invoke } from "../platform/product-command.js";
import { useWorkspaceScope } from "../platform/workspace-cache.js";

export type InboxStatus = "open" | "claimed" | "done";
export type InboxFilter = "all" | InboxStatus;
export type InboxAction =
  | { action: "claim" | "release" | "complete" }
  | { action: "assign"; agentConnectionId: string };

export interface InboxAccount {
  accountId: string;
  serviceOrigin: string;
}

export interface InboxMessage {
  id: string;
  projectId: string | null;
  projectName: string | null;
  title: string;
  preview: string;
  createdAt: string;
  lastActivityAt?: string;
  replyCount?: number;
  status: InboxStatus;
  revision: number;
  author?: string | null;
  authorName: string;
  sourceAgent?: string;
  sourceAgentFromConnection?: boolean;
  claimedByName: string | null;
  claimedByYou: boolean;
  assignedAgentName?: string;
}

export interface InboxAssignableAgent {
  id: string;
  name: string;
  createdAt: string;
}

type InboxImageType = "image/png" | "image/jpeg" | "image/gif" | "image/webp";

export interface InboxImage {
  id: string;
  name: string;
  contentType: InboxImageType;
}

export interface InboxImageUpload extends Omit<InboxImage, "id"> {
  data: string;
}

export interface InboxDetail extends InboxMessage {
  body: string;
  metadata?: Record<string, unknown>;
  assignableAgents?: InboxAssignableAgent[];
  images?: InboxImage[];
}

export interface InboxReply {
  id: string;
  messageId: string;
  body: string;
  authorName: string;
  sourceAgent?: string;
  sourceAgentFromConnection?: boolean;
  createdAt: string;
  images?: InboxImage[];
}

interface ReplyPage {
  items: InboxReply[];
  nextCursor: string | null;
}

interface InboxPage {
  items: InboxMessage[];
  nextCursor: string | null;
  projects: { id: string; name: string }[];
  privateAvailable: boolean;
  detailsSupported?: boolean;
  threadsSupported?: boolean;
  imagesSupported?: boolean;
}

export type InboxDestinations = Pick<
  InboxPage,
  "projects" | "privateAvailable" | "detailsSupported" | "imagesSupported"
>;

interface SendMessage {
  id: string;
  projectId?: string;
  title: string;
  body: string;
  author?: string;
  metadata?: Record<string, unknown>;
  images?: InboxImageUpload[];
}

type InboxFailure =
  | "unsupported"
  | "unavailable"
  | "conflict"
  | "scope_changed"
  | "images_too_large"
  | "invalid_submission";

export function inboxFailure(failure: unknown, code: InboxFailure) {
  return (
    typeof failure === "object" &&
    failure !== null &&
    "code" in failure &&
    failure.code === code
  );
}

export function inboxAccessLost(failure: unknown) {
  return (
    inboxFailure(failure, "unavailable") ||
    inboxFailure(failure, "scope_changed")
  );
}

function inboxRequest<T>(
  account: InboxAccount,
  action: "list" | "read" | "send" | "update" | "replies" | "reply" | "image",
  input: object,
) {
  return invoke<T>("inbox_command", { ...account, action, input });
}

export function useInbox(account: InboxAccount, filter: InboxFilter) {
  const scope = useWorkspaceScope();
  return useInfiniteQuery({
    queryKey: ["inbox", scope, "list", filter],
    queryFn: ({ pageParam }) => listInbox(account, filter, pageParam),
    initialPageParam: "",
    getNextPageParam: (page) => page.nextCursor ?? undefined,
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
}

function listInbox(
  account: InboxAccount,
  filter: InboxFilter,
  cursor: string | null,
) {
  return inboxRequest<InboxPage>(account, "list", {
    ...(filter === "all" ? {} : { status: filter }),
    ...(cursor ? { cursor } : {}),
  });
}

function inboxCountKey(scope: string) {
  return ["inbox", scope, "list", "open-count"] as const;
}

async function countOpenMessages(account: InboxAccount, signal: AbortSignal) {
  const messages = new Set<string>();
  const cursors = new Set<string>();
  let cursor: string | null = null;
  do {
    signal.throwIfAborted();
    const page = await listInbox(account, "open", cursor);
    for (const message of page.items) messages.add(message.id);
    cursor = page.nextCursor;
    if (cursor) {
      if (cursors.has(cursor))
        throw new Error("Inbox pagination did not advance");
      cursors.add(cursor);
    }
  } while (cursor);
  return messages.size;
}

export function useOpenInboxCount(account: InboxAccount | null) {
  const scope = useWorkspaceScope();
  const query = useQuery({
    queryKey: inboxCountKey(scope),
    queryFn: account
      ? ({ signal }) => countOpenMessages(account, signal)
      : skipToken,
    staleTime: 0,
    refetchOnWindowFocus: true,
    refetchOnReconnect: true,
  });
  return query.isError ? undefined : query.data;
}

async function invalidateInbox(
  client: QueryClient,
  scope: string,
  group?: "list",
) {
  await client.cancelQueries({ queryKey: inboxCountKey(scope), exact: true });
  return client.invalidateQueries({
    queryKey: group ? ["inbox", scope, group] : ["inbox", scope],
  });
}

export function useInboxMessage(account: InboxAccount, id: string) {
  const scope = useWorkspaceScope();
  return useQuery({
    queryKey: ["inbox", scope, "message", id],
    queryFn: () => inboxRequest<InboxDetail>(account, "read", { id }),
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
}

export function useInboxImage(
  account: InboxAccount,
  messageId: string,
  imageId: string,
) {
  const scope = useWorkspaceScope();
  return useQuery({
    queryKey: ["inbox", scope, "image", messageId, imageId],
    queryFn: () =>
      inboxRequest<string>(account, "image", { messageId, imageId }),
    gcTime: 0,
    retry: false,
  });
}

export function useRefreshInbox() {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  return () => void invalidateInbox(client, scope);
}

export function useInboxReplies(
  account: InboxAccount,
  messageId: string,
  enabled: boolean,
) {
  const scope = useWorkspaceScope();
  return useInfiniteQuery({
    queryKey: ["inbox", scope, "replies", messageId],
    enabled,
    queryFn: ({ pageParam }) =>
      inboxRequest<ReplyPage>(account, "replies", {
        messageId,
        ...(pageParam ? { cursor: pageParam } : {}),
      }),
    initialPageParam: "",
    getNextPageParam: (page) => page.nextCursor ?? undefined,
    staleTime: 0,
    refetchOnWindowFocus: true,
  });
}

export function useReplyToInboxMessage(
  account: InboxAccount,
  messageId: string,
) {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (reply: {
      id: string;
      body: string;
      images?: InboxImageUpload[];
    }) => inboxRequest<InboxReply>(account, "reply", { messageId, ...reply }),
    onSuccess: () => {
      // A retried reply may have been accepted before the current reply pages.
      // Refetch with the server's cursors to keep the timeline in order.
      void invalidateInbox(client, scope);
    },
    onError: (failure) => {
      if (inboxAccessLost(failure)) void invalidateInbox(client, scope);
    },
  });
}

export function useSendInboxMessage(account: InboxAccount) {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (draft: SendMessage) =>
      inboxRequest<InboxDetail>(account, "send", draft),
    onSuccess: () => {
      void invalidateInbox(client, scope, "list");
    },
  });
}

export function useUpdateInboxMessage(account: InboxAccount, id: string) {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  const detailKey = ["inbox", scope, "message", id];
  return useMutation({
    mutationFn: (input: InboxAction & { expectedRevision: number }) =>
      inboxRequest<InboxDetail>(account, "update", { id, ...input }),
    onSuccess: async (message, { action }) => {
      await client.cancelQueries({ queryKey: detailKey, exact: true });
      client.setQueryData(detailKey, message);
      void invalidateInbox(client, scope, "list");
      if (action === "release")
        void client.invalidateQueries({ queryKey: detailKey, exact: true });
    },
    onError: (failure) => {
      if (
        inboxFailure(failure, "conflict") ||
        inboxFailure(failure, "unavailable")
      )
        return invalidateInbox(client, scope);
    },
  });
}
