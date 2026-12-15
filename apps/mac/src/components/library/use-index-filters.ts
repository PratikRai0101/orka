import { useCallback, useEffect, useState } from "react";
import type { Resource } from "@portable/protocol";
import {
  defaultIndexFilters,
  indexPages,
  type IndexFilters,
} from "./index-pages.js";

type Kind = Resource["kind"];
const opening = (kind: Kind): IndexFilters => ({
  ...defaultIndexFilters,
  sort: indexPages[kind].defaultSort,
});
const initial: Record<Kind, IndexFilters> = {
  memory: opening("memory"),
  skill: opening("skill"),
  session: opening("session"),
  plan: opening("plan"),
};

export function useIndexFilters(scope: string) {
  const [stored, setStored] = useState({
    scope,
    filters: initial,
  });
  const current = stored.scope === scope ? stored : { scope, filters: initial };
  useEffect(() => {
    setStored({ scope, filters: initial });
  }, [scope]);
  const set = useCallback(
    (kind: Kind, next: IndexFilters) => {
      setStored((stored) =>
        stored.scope === scope
          ? { ...stored, filters: { ...stored.filters, [kind]: next } }
          : { scope, filters: { ...initial, [kind]: next } },
      );
    },
    [scope],
  );
  return {
    filters: current.filters,
    set,
  };
}
