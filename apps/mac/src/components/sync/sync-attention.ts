import type { ReviewRequest, SessionConflict } from "@portable/protocol";
import type {
  Binding,
  LocalDraft,
  ProjectResource,
  Snapshot,
} from "../../types.js";
import { actionableRequest, visibleRequest } from "../../lib/features.js";

export const bindingResourceId = (binding: Binding) =>
  binding.resourceId ?? binding.base?.resourceId;
export const bindingProjectId = (binding: Binding) =>
  binding.projectId ?? binding.base?.projectId;

function uniqueResourceId(ids: (string | undefined | null)[]) {
  const unique = [...new Set(ids.filter((id): id is string => Boolean(id)))];
  return unique.length === 1 ? unique[0] : undefined;
}

export function latestProjectDrafts(drafts: LocalDraft[], projectId: string) {
  const latest = new Map<string, LocalDraft>();
  for (const draft of drafts) {
    if (draft.projectId !== projectId) continue;
    const previous = latest.get(draft.resource.resourceId);
    if (
      !previous ||
      (draft.updatedAt ?? draft.createdAt) >
        (previous.updatedAt ?? previous.createdAt)
    )
      latest.set(draft.resource.resourceId, draft);
  }
  return [...latest.values()];
}

export interface AttentionItem {
  key: string;
  title: string;
  resourceId?: string;
  kind?: ProjectResource["kind"];
  sourceId?: string;
  messages: string[];
  errors: Snapshot["errors"];
  paths: string[];
  requests: ReviewRequest[];
  conflicts: SessionConflict[];
  uploads: Snapshot["outbox"];
  binding?: Binding;
  draft?: LocalDraft;
}

export interface ProjectAttention {
  items: AttentionItem[];
  waitingRequests: ReviewRequest[];
  historyRequests: ReviewRequest[];
}

const skillConflictMessages = new Set([
  "Local skill edits preserved; resolve them before applying the shared update",
  "Skill copies differ between .agents/skills and .claude/skills. Review and align them to resume this skill's sync; both local copies are preserved.",
]);
export const isSkillConflictMessage = (message: string) =>
  skillConflictMessages.has(message);

export const isOnlyMeSkillIssue = (projectId: string, source: string) =>
  source.startsWith(`${projectId}:only-me-skill:`);

const onlyMeSkillName = (projectId: string, source: string) =>
  source
    .slice(`${projectId}:only-me-skill:`.length)
    .split(":")
    .slice(1)
    .join(":") || "Only me skill";

export const accountIssues = (state: Snapshot) =>
  state.errors.filter((error) =>
    error.source.startsWith("history:unattributed:"),
  );

type AttentionRecords = Pick<
  Snapshot,
  | "resources"
  | "bindings"
  | "conflicts"
  | "outbox"
  | "errors"
  | "reviewRequests"
  | "drafts"
>;

export function scanTarget(projectId: string, source: string) {
  const prefix = `${projectId}:`;
  if (!source.startsWith(prefix)) return;
  const scan = /^(?:(?:source:)?([^:]+):)?scan:(.+)$/.exec(
    source.slice(prefix.length),
  );
  if (scan) return { sourceId: scan[1], target: scan[2] };
}

export function workspaceAttention(
  state: AttentionRecords & Pick<Snapshot, "projects">,
) {
  const byProject = new Map<string, Required<AttentionRecords>>();
  for (const project of state.projects)
    byProject.set(project.id, {
      resources: [],
      bindings: [],
      conflicts: [],
      outbox: [],
      errors: [],
      reviewRequests: [],
      drafts: [],
    });
  const owners =
    state.errors.length || state.conflicts.length
      ? new Map<string, string>()
      : null;
  for (const draft of state.drafts ?? []) {
    byProject.get(draft.projectId)?.drafts.push(draft);
    owners?.set(draft.resource.resourceId, draft.projectId);
  }
  for (const resource of state.resources) {
    byProject.get(resource.projectId)?.resources.push(resource);
    owners?.set(resource.resourceId, resource.projectId);
  }
  for (const request of state.reviewRequests ?? [])
    byProject.get(request.projectId)?.reviewRequests.push(request);
  for (const binding of state.bindings) {
    const id = bindingProjectId(binding);
    if (id) byProject.get(id)?.bindings.push(binding);
  }
  for (const upload of state.outbox)
    byProject.get(upload.project)?.outbox.push(upload);
  for (const conflict of state.conflicts) {
    const id = owners?.get(conflict.resourceId);
    if (id) byProject.get(id)?.conflicts.push(conflict);
  }
  for (const error of state.errors) {
    const id = owners?.get(error.source) ?? error.source.split(":", 1)[0];
    byProject.get(id)?.errors.push(error);
  }
  return state.projects.map((project) => {
    const records = byProject.get(project.id)!;
    return {
      project,
      resources: records.resources,
      outbox: records.outbox,
      ...projectAttention(records, project.id),
    };
  });
}

function indexBindingPaths(
  bindings: Binding[],
  resources: Map<string, ProjectResource>,
  projectId: string,
) {
  const paths = new Map<string, ProjectResource[]>();
  for (const binding of bindings) {
    if (bindingProjectId(binding) !== projectId) continue;
    const id = bindingResourceId(binding);
    const resource = id ? resources.get(id) : undefined;
    if (!resource || (resource.kind !== "session" && resource.kind !== "plan"))
      continue;
    for (const path of binding.paths ?? []) {
      const entries = paths.get(path);
      if (entries) entries.push(resource);
      else paths.set(path, [resource]);
    }
  }
  return paths;
}

export function projectAttention(
  state: AttentionRecords,
  projectId: string,
): ProjectAttention {
  const resources = new Map<string, ProjectResource>();
  for (const resource of state.resources)
    if (resource.projectId === projectId)
      resources.set(resource.resourceId, resource);
  const items = new Map<string, AttentionItem>();
  const outbox = state.outbox.filter((entry) => entry.project === projectId);
  const requests = (state.reviewRequests ?? []).filter(
    (request) => request.projectId === projectId && visibleRequest(request),
  );
  const allDrafts = (state.drafts ?? []).filter(
    (d) => d.projectId === projectId,
  );
  const knownResources = allDrafts.length
    ? new Map([
        ...allDrafts.map(
          (draft) => [draft.resource.resourceId, draft.resource] as const,
        ),
        ...resources,
      ])
    : resources;
  let bindingPaths: ReturnType<typeof indexBindingPaths> | undefined;
  const errorResourceId = (source: string): string | undefined => {
    if (knownResources.has(source)) return source;
    const installation = `${projectId}:installation:`;
    if (source.startsWith(installation)) {
      const id = source.slice(installation.length);
      return knownResources.has(id) ? id : undefined;
    }
    const publication = `${projectId}:publish:`;
    if (source.startsWith(publication)) {
      const id = source.slice(publication.length);
      return uniqueResourceId([
        ...requests
          .filter((request) => request.id === id)
          .map((request) => request.resourceId),
        ...outbox
          .filter((upload) => upload.id === id)
          .map((upload) => upload.resourceId),
        ...allDrafts
          .filter((draft) =>
            [
              draft.id,
              draft.requestId,
              draft.request?.id,
              draft.submission?.id,
            ].includes(id),
          )
          .map(
            (draft) =>
              draft.submission?.resource?.resourceId ??
              draft.request?.resourceId ??
              draft.resource.resourceId,
          ),
      ]);
    }
    const scan = scanTarget(projectId, source);
    if (!scan) return;
    const { sourceId, target } = scan;
    if (target.startsWith("/")) {
      bindingPaths ??= indexBindingPaths(
        state.bindings,
        knownResources,
        projectId,
      );
      const exact = knownResources.get(target);
      return uniqueResourceId([
        exact && exact.sourceId === sourceId ? exact.resourceId : undefined,
        ...(bindingPaths.get(target) ?? [])
          .filter((resource) => resource.sourceId === sourceId)
          .map((resource) => resource.resourceId),
      ]);
    }
    return uniqueResourceId(
      [...knownResources.values()]
        .filter((resource) => {
          if (resource.sourceId !== sourceId) return false;
          if (target.startsWith("skills/"))
            return (
              resource.kind === "skill" &&
              resource.logicalPath === target.slice("skills/".length)
            );
          if (target.startsWith("instructions/"))
            return (
              resource.kind === "memory" && resource.logicalPath === target
            );
          if (target.startsWith("plan:")) {
            const embedded =
              /^plan:(codex|claude)\/([^/]+)\/(plan|progress)\.md$/.exec(
                target,
              );
            return (
              embedded !== null &&
              resource.kind === "plan" &&
              resource.source === embedded[1] &&
              resource.logicalPath ===
                `${embedded[1]}/sessions/${embedded[2]}/${embedded[3]}.md`
            );
          }
          return resource.resourceId === target;
        })
        .map((resource) => resource.resourceId),
    );
  };
  const activeDrafts = latestProjectDrafts(
    allDrafts.filter(
      (draft) =>
        !draft.automaticSharing && ["local", "stale"].includes(draft.status),
    ),
    projectId,
  );
  const item = (key: string, resourceId?: string, title?: string) => {
    const resource = resourceId
      ? (resources.get(resourceId) ?? knownResources.get(resourceId))
      : undefined;
    const existing = items.get(key);
    if (existing) return existing;
    const result: AttentionItem = {
      key,
      resourceId,
      title: resource?.title ?? title ?? "Sync issue",
      kind: resource?.kind,
      sourceId: resource?.sourceId,
      messages: [],
      errors: [],
      paths: [],
      requests: [],
      conflicts: [],
      uploads: [],
    };
    items.set(key, result);
    return result;
  };
  for (const request of requests) {
    if (!actionableRequest(request)) continue;
    const key = request.resourceId ?? `request:${request.id}`;
    item(key, request.resourceId, request.title).requests.push(request);
  }
  for (const conflict of state.conflicts) {
    if (!resources.has(conflict.resourceId)) continue;
    item(conflict.resourceId, conflict.resourceId).conflicts.push(conflict);
  }
  for (const binding of state.bindings) {
    const resourceId = bindingResourceId(binding);
    if (
      bindingProjectId(binding) !== projectId ||
      !resourceId ||
      !resources.has(resourceId) ||
      !["review_pending", "update_available", "locally_modified"].includes(
        binding.installationState ?? "",
      )
    )
      continue;
    const entry = item(resourceId, resourceId);
    entry.binding = binding;
    entry.paths.push(...(binding.paths ?? []));
  }
  for (const draft of activeDrafts) {
    const entry = item(
      draft.resource.resourceId,
      draft.resource.resourceId,
      draft.resource.title,
    );
    entry.draft = draft;
    entry.kind ??= draft.resource.kind;
  }
  for (const upload of outbox) {
    if (!upload.error) continue;
    const entry = item(
      upload.resourceId ?? `upload:${upload.id}`,
      upload.resourceId ?? undefined,
      upload.title ?? "Failed upload",
    );
    entry.kind ??= upload.kind ?? undefined;
    entry.uploads.push(upload);
    entry.messages.push(upload.error);
  }
  for (const error of state.errors) {
    const resourceId = errorResourceId(error.source);
    if (
      !resourceId &&
      error.source !== projectId &&
      !error.source.startsWith(projectId + ":")
    )
      continue;
    const entry = item(
      resourceId ?? `issue:${error.source}`,
      resourceId,
      resourceId
        ? undefined
        : error.source === projectId
          ? "Project sync"
          : isOnlyMeSkillIssue(projectId, error.source)
            ? onlyMeSkillName(projectId, error.source)
            : error.source.slice(projectId.length + 1),
    );
    entry.errors.push(error);
    entry.messages.push(error.error);
  }
  for (const entry of items.values()) {
    entry.messages = [...new Set(entry.messages)];
    entry.paths = [...new Set(entry.paths)];
  }
  return {
    items: [...items.values()],
    waitingRequests: requests.filter(
      (r) => r.status === "pending" && !r.canReview,
    ),
    historyRequests: requests.filter((r) => r.status !== "pending"),
  };
}
