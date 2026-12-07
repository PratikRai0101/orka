import {
  useInfiniteQuery,
  useMutation,
  useQuery,
  useQueryClient,
} from "@tanstack/react-query";
import { invoke } from "../platform/product-command.js";
import { useWorkspaceScope } from "../platform/workspace-cache.js";

export type InboxStatus = "open" | "claimed" | "done";
export type InboxFilter = "all" | InboxStatus;
export type InboxAction = "claim" | "release" | "complete";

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
  status: InboxStatus;
  revision: number;
  author?: string | null;
  authorName: string;
  claimedByName: string | null;
  claimedByYou: boolean;
}

export interface InboxDetail extends InboxMessage {
  body: string;
  metadata?: Record<string, unknown>;
}

interface InboxPage {
  items: InboxMessage[];
  nextCursor: string | null;
  projects: { id: string; name: string }[];
  privateAvailable: boolean;
  detailsSupported?: boolean;
}

export type InboxDestinations = Pick<
  InboxPage,
  "projects" | "privateAvailable" | "detailsSupported"
>;

interface SendMessage {
  id: string;
  projectId?: string;
  title: string;
  body: string;
  author?: string;
  metadata?: Record<string, unknown>;
}

type InboxFailure =
  "unsupported" | "unavailable" | "conflict" | "scope_changed";

export function inboxFailure(failure: unknown, code: InboxFailure) {
  return (
    typeof failure === "object" &&
    failure !== null &&
    "code" in failure &&
    failure.code === code
  );
}

function inboxRequest<T>(
  account: InboxAccount,
  action: "list" | "read" | "send" | "update",
  input: object,
) {
  return invoke<T>("inbox_command", { ...account, action, input });
}

export function useInbox(account: InboxAccount, filter: InboxFilter) {
  const scope = useWorkspaceScope();
  return useInfiniteQuery({
    queryKey: ["inbox", scope, "list", filter],
    queryFn: ({ pageParam }) =>
      inboxRequest<InboxPage>(account, "list", {
        ...(filter === "all" ? {} : { status: filter }),
        ...(pageParam ? { cursor: pageParam } : {}),
      }),
    initialPageParam: "",
    getNextPageParam: (page) => page.nextCursor ?? undefined,
    staleTime: 0,
    refetchOnWindowFocus: true,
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

export function useSendInboxMessage(account: InboxAccount) {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  return useMutation({
    mutationFn: (draft: SendMessage) =>
      inboxRequest<InboxDetail>(account, "send", draft),
    onSuccess: () => {
      void client.invalidateQueries({ queryKey: ["inbox", scope, "list"] });
    },
  });
}

export function useUpdateInboxMessage(account: InboxAccount, id: string) {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  const detailKey = ["inbox", scope, "message", id];
  const listKey = ["inbox", scope, "list"];
  return useMutation({
    mutationFn: (input: { action: InboxAction; expectedRevision: number }) =>
      inboxRequest<InboxDetail>(account, "update", { id, ...input }),
    onSuccess: async (message) => {
      await client.cancelQueries({ queryKey: detailKey, exact: true });
      client.setQueryData(detailKey, message);
      void client.invalidateQueries({ queryKey: listKey });
    },
    onError: (failure) => {
      if (
        inboxFailure(failure, "conflict") ||
        inboxFailure(failure, "unavailable")
      )
        return client.invalidateQueries({ queryKey: ["inbox", scope] });
    },
  });
}
