import { useEffect, useRef } from "react";
import {
  useInfiniteQuery,
  useQueryClient,
  type InfiniteData,
  type QueryClient,
  type QueryKey,
} from "@tanstack/react-query";
import { invoke } from "../platform/product-command.js";
import type { ProjectResource, SessionPage } from "../../types.js";
import { useWorkspaceScope } from "../platform/workspace-cache.js";

const SESSION_PAGE_SIZE = 40;
const SESSION_PAGE_LIMIT = 200;

export class SessionMessagesQuery {
  static key(scope: string, id: string, conflict: string, content: string) {
    return [...this.sessionKey(scope, id, conflict), content] as const;
  }

  static options(scope: string, id: string, conflict: string, content: string) {
    return {
      queryKey: this.key(scope, id, conflict, content),
      staleTime: Infinity,
      queryFn: (context: { pageParam: { offset: number; limit: number } }) =>
        invoke<SessionPage>("session_messages", {
          id,
          conflictId: conflict || null,
          ...context.pageParam,
        }),
      getNextPageParam: (last: SessionPage, pages: SessionPage[]) => {
        const offset = pages.flatMap((page) => page.messages ?? []).length;
        return offset < (last.total ?? offset)
          ? { offset, limit: SESSION_PAGE_SIZE }
          : undefined;
      },
    };
  }

  static prefetch(
    client: QueryClient,
    scope: string,
    session: ProjectResource,
  ) {
    if (session.kind !== "session" || session.oversizedLocalSession) return;
    return client.prefetchInfiniteQuery({
      ...this.options(
        scope,
        session.resourceId,
        "",
        session.files.map((file) => file.hash).join(":"),
      ),
      initialPageParam: { offset: 0, limit: SESSION_PAGE_SIZE },
    });
  }

  static sameSession(a: QueryKey, b: QueryKey) {
    return a.slice(0, 4).every((part, index) => part === b[index]);
  }

  static async markConversationStale(
    client: QueryClient,
    scope: string,
    id: string,
  ) {
    const queryKey = this.sessionKey(scope, id, "");
    await client.cancelQueries({ queryKey });
    await client.invalidateQueries({ queryKey, refetchType: "none" });
  }

  private static sessionKey(scope: string, id: string, conflict: string) {
    return ["session-messages", scope, id, conflict] as const;
  }
}

export function useSessionMessages(
  id: string,
  conflictId: string,
  contentKey: string,
  refreshOnMount = false,
  enabled = true,
) {
  const scope = useWorkspaceScope();
  const client = useQueryClient();
  const options = SessionMessagesQuery.options(
    scope,
    id,
    conflictId,
    contentKey,
  );
  const key = options.queryKey;
  const pendingAtMount = useRef(
    enabled &&
      refreshOnMount &&
      !conflictId &&
      client.getQueryState(key)?.fetchStatus === "fetching",
  );
  const previous = useRef<{
    key: QueryKey;
    data: InfiniteData<SessionPage>;
  } | null>(null);
  if (
    previous.current &&
    !SessionMessagesQuery.sameSession(previous.current.key, key)
  )
    previous.current = null;
  const earlier = previous.current?.data;
  const shown =
    earlier?.pages.flatMap((page) => page.messages ?? []).length ?? 0;
  const query = useInfiniteQuery({
    ...options,
    enabled,
    refetchOnMount: refreshOnMount && !conflictId ? "always" : !conflictId,
    initialPageParam: {
      offset: 0,
      limit: Math.min(Math.max(shown, SESSION_PAGE_SIZE), SESSION_PAGE_LIMIT),
    },
  });
  useEffect(() => {
    if (!enabled || !pendingAtMount.current) return;
    pendingAtMount.current = false;
    const filters = {
      queryKey: SessionMessagesQuery.key(scope, id, conflictId, contentKey),
      exact: true,
    };
    let active = true;
    void client.cancelQueries(filters).then(() => {
      if (active) void client.refetchQueries({ ...filters, type: "active" });
    });
    return () => {
      active = false;
    };
  }, [client, scope, id, conflictId, contentKey, enabled]);
  if (query.data) previous.current = { key, data: query.data };
  const data = query.data ?? earlier;
  const messages = data?.pages.flatMap((page) => page.messages ?? []);
  const last = data?.pages[data.pages.length - 1];
  const loading = query.isFetching;
  const refreshingSnapshot =
    !conflictId && loading && !query.isFetchingNextPage;
  const error = query.error ? String(query.error) : "";
  return {
    messages: messages ?? [],
    // Paging can cross a live-file update. Keep the identity of the first displayed page.
    sessionSnapshot:
      last?.removed || refreshingSnapshot
        ? null
        : (data?.pages[0]?.sessionSnapshot ?? null),
    total: last ? (last.total ?? messages?.length ?? 0) : null,
    loading,
    pending: query.isPending && !data,
    error,
    removed: last?.removed === true,
    hasMore: query.hasNextPage,
    loadMore: () => {
      if (
        !loading &&
        !error &&
        !client.getQueryState(key)?.isInvalidated &&
        query.hasNextPage
      )
        void query.fetchNextPage();
    },
    retry: () =>
      void (query.isFetchNextPageError
        ? query.fetchNextPage()
        : query.refetch()),
  };
}
