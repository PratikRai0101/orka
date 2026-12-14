import { useEffect, useState } from "react";
import {
  useQuery,
  useQueryClient,
  type QueryClient,
} from "@tanstack/react-query";
import { invoke } from "../platform/product-command.js";
import type { WorkspaceResource as Resource } from "../../types.js";
import type { Inspection } from "../../types.js";
import type { SkillMarkdown } from "./skill-markdown.js";

export type SkillSummary = Omit<SkillMarkdown, "body">;
export type SkillSummaries = Record<string, SkillSummary | null>;
export const skillSummaryKey = (skill: Resource) =>
  `${skill.projectId}:${skill.resourceId}:${skill.revision}:${skill.files.find((file) => file.path === "SKILL.md")?.hash ?? ""}`;
const skillMarkdown = (scope: string, id: string, key: string) => ({
  queryKey: ["skill-markdown", scope, key],
  staleTime: Infinity,
  gcTime: Infinity,
  queryFn: async (): Promise<SkillSummary | null> => {
    const value = await invoke<Inspection>("inspect_resource", {
      id,
      file: "SKILL.md",
      conflictId: null,
    });
    if (value.content === null) return null;
    const { readSkillMarkdown } = await import("./skill-markdown.js");
    const { name, description, invalid } = readSkillMarkdown(value.content);
    return { name, description, invalid };
  },
});
const settledSummary = (
  client: QueryClient,
  scope: string,
  { id, key }: { id: string; key: string },
) => {
  const state = client.getQueryState<SkillSummary | null>(
    skillMarkdown(scope, id, key).queryKey,
  );
  return state?.status === "error" && state.data === undefined
    ? null
    : state?.data;
};

export function useSkillMetadata(skill: Resource, scope: string) {
  const key = skill.kind === "skill" ? skillSummaryKey(skill) : "";
  const { data } = useQuery({
    ...skillMarkdown(scope, skill.resourceId, key),
    enabled: Boolean(key),
  });
  return data ?? null;
}

export function useSkillSummaries(
  resources: Resource[],
  scope: string,
): SkillSummaries {
  const client = useQueryClient();
  const manifest = JSON.stringify(
    resources
      .filter((resource) => resource.kind === "skill")
      .map((skill) => ({
        id: skill.resourceId,
        key: skillSummaryKey(skill),
      })),
  );
  const [result, setResult] = useState<{
    scope: string;
    summaries: SkillSummaries;
  }>(() => ({ scope, summaries: {} }));
  useEffect(() => {
    const items: { id: string; key: string }[] = JSON.parse(manifest);
    let cancelled = false;
    let index = 0;
    setResult({
      scope,
      summaries: Object.fromEntries(
        items
          .map((item) => [item.key, settledSummary(client, scope, item)])
          .filter(([, summary]) => summary !== undefined),
      ),
    });
    async function worker() {
      while (!cancelled && index < items.length) {
        const item = items[index++];
        const settled = settledSummary(client, scope, item);
        const summary =
          settled !== undefined
            ? settled
            : await client
                .query(skillMarkdown(scope, item.id, item.key))
                .catch(() => null);
        if (!cancelled)
          setResult((current) => ({
            scope,
            summaries: {
              ...(current.scope === scope ? current.summaries : {}),
              [item.key]: summary,
            },
          }));
      }
    }
    void Promise.all(Array.from({ length: 4 }, () => worker()));
    return () => {
      cancelled = true;
    };
  }, [client, manifest, scope]);
  return result.scope === scope ? result.summaries : {};
}
