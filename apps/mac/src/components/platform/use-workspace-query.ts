import { useCallback, useEffect, useRef, useState } from "react";
import { hashKey, useQuery, useQueryClient } from "@tanstack/react-query";
import { useWorkspaceScope } from "./workspace-cache.js";

const stillLoadingAfterMs = 8000;

export function useWorkspaceQuery<T>(
  [name, ...key]: string[],
  load: () => Promise<T>,
  initial: T | null = null,
  revision?: number | string,
  enabled = true,
) {
  const client = useQueryClient();
  const scope = useWorkspaceScope();
  const queryKey = [name, scope, ...key];
  const queryHash = hashKey(queryKey);
  const result = useQuery({
    queryKey,
    queryFn: load,
    initialData: initial ?? undefined,
    enabled,
    refetchOnMount: "always",
  });
  const { refetch, isFetching } = result;
  const seen = useRef([queryHash, revision]);
  useEffect(() => {
    const [seenHash, seenRevision] = seen.current;
    seen.current = [queryHash, revision];
    if (seenHash !== queryHash || seenRevision === revision) return;
    let active = true;
    void client
      .getQueryCache()
      .get(queryHash)
      ?.cancel({ revert: true })
      .then(() => {
        if (active) void refetch();
      });
    return () => {
      active = false;
    };
  }, [client, queryHash, revision, refetch]);
  const [extended, setExtended] = useState(false);
  useEffect(() => {
    if (!isFetching) return;
    const timer = setTimeout(() => setExtended(true), stillLoadingAfterMs);
    return () => {
      clearTimeout(timer);
      setExtended(false);
    };
  }, [isFetching]);
  const reload = useCallback(async () => {
    const latest = await refetch();
    if (latest.isError) throw latest.error;
    return latest.data ?? null;
  }, [refetch]);
  const refresh = useCallback(() => reload().catch(() => null), [reload]);
  return {
    result,
    data: result.data ?? null,
    error: result.error && !isFetching ? String(result.error) : "",
    loading: isFetching,
    extended,
    refresh,
    reload,
    confirm: (value: T) => {
      void client.cancelQueries({ queryKey, exact: true });
      client.setQueryData(queryKey, value);
    },
  };
}
