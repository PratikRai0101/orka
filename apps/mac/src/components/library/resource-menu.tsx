import { productAction } from "../platform/desktop-usage.js";
import {
  BookOpenIcon,
  CodeIcon,
  CloudIcon,
  CopyIcon,
  DownloadIcon,
  EllipsisIcon,
  EyeIcon,
  FileIcon,
  FilesIcon,
  FileTextIcon,
  FolderIcon,
  GitCompareIcon,
  GitForkIcon,
  LinkIcon,
  RefreshCwIcon,
  Share2Icon,
  TrashIcon,
  UploadIcon,
} from "lucide-react";
import React, {
  createContext,
  useCallback,
  useContext,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { Channel } from "@tauri-apps/api/core";
import { QueryClientContext, useQuery } from "@tanstack/react-query";
import { invoke } from "../platform/product-command.js";
import { fileManagerAction } from "../platform/file-manager.js";
import type {
  HandoffSessionSelection,
  Project,
  ProjectResource,
  SessionSnapshotSelection,
  Snapshot,
  SyncProgress,
} from "../../types.js";
import {
  ItemContextMenu,
  ItemMenuButton,
  type ItemMenuAction,
} from "../ui/item-menu.js";
import { Modal } from "../ui/modal.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { MarkdownMarkIcon } from "../ui/icons.js";
import { SessionLauncher } from "../sessions/session-launcher.js";
import { SessionMessagesQuery } from "../sessions/use-session-messages.js";
import {
  resourceInspection,
  type ResourceComparison,
  type ResourceView,
} from "../reader/use-resource-view.js";
import { sourcePath } from "../projects/project-sources.js";
import { inactiveReason } from "../projects/project-inactive.js";
import { isSnapshotSource, sourceName } from "../projects/source-label.js";
import { skillReviewState } from "../skills/skill-review-state.js";
import {
  sessionTool,
  useResourceActions,
  type Run,
} from "./use-resource-actions.js";
import { QueuedUploadReview } from "../sharing/queued-upload-review.js";
import { ArtifactLinkDialog } from "./artifact-link-dialog.js";
import { BrowserHandoffDialog } from "../sharing/browser-handoff-dialog.js";
import { PrivateCloudDialog } from "../sharing/private-cloud-dialog.js";
import { useWorkspaceScope } from "../platform/workspace-cache.js";
import { isConsumer } from "../access/knowledge-roles.js";
import {
  fileSize,
  ShareDialog,
  type ShareDialogContext,
} from "../sharing/share-dialog.js";

export { fileSize };

type ResourceRequest =
  | "share"
  | "delete"
  | "launch"
  | "retry-upload"
  | "public-link"
  | "browser-handoff"
  | "private-cloud";

interface ResourceMenuContextValue {
  scope: string;
  state: Snapshot;
  busy: boolean;
  browserHandoffOrigin: string | null;
  privateCloud: boolean;
  teamCompactSessions: boolean;
  sharedArtifact: (resource: ProjectResource) => ProjectResource | undefined;
  act: Run;
  onOpen: (resource: ProjectResource, compare?: ResourceComparison) => void;
  onReview: (resource: ProjectResource, mode: "incoming" | "outgoing") => void;
  onOpenRequests: ShareDialogContext["onOpenRequests"];
  onNotice: (message: string) => void;
  onError: (message: string) => void;
  onRefresh: () => Promise<Snapshot | undefined>;
  isCurrent: (resource: ProjectResource) => boolean;
  request: (
    kind: ResourceRequest,
    resource: ProjectResource,
    options?: {
      uploadId?: string;
      sessionSelection?: SessionSnapshotSelection | null;
      handoffSelection?: HandoffSessionSelection | null;
      returnFocus?: () => HTMLElement | null;
    },
  ) => void;
  reviewUpload: (uploadId: string) => void;
}

const ResourceMenuContext = createContext<ResourceMenuContextValue | null>(
  null,
);
const isSnapshotSession = (resource: ProjectResource) =>
  resource.kind === "session" && isSnapshotSource(resource.source);

// A Pi, OpenCode or Antigravity session row exposes Orka's private copy of the
// live session, not the shared snapshot. Later private turns must not
// invalidate a review of that snapshot.
const identity = (resource: ProjectResource) => {
  const snapshot = isSnapshotSession(resource);
  return JSON.stringify([
    resource.projectId,
    resource.resourceId,
    Boolean(resource.oversizedLocalSession),
    snapshot
      ? (resource.sharedRevision ?? resource.revision)
      : resource.revision,
    snapshot ? null : resource.hash,
    snapshot ? null : resource.files,
  ]);
};

const resourceKey = (resource: ProjectResource) =>
  `${resource.projectId}/${resource.resourceId}`;

export function canDeleteSharedResource(
  resource: ProjectResource,
  project: Project,
  state: Snapshot,
) {
  if (
    resource.local ||
    (resource.localChanges && !isSnapshotSession(resource)) ||
    resource.revision < 1 ||
    resource.deleted
  )
    return false;
  if (
    resource.kind === "memory" &&
    (!project.governed ||
      resource.source !== "shared" ||
      resource.logicalPath.startsWith("instructions/"))
  )
    return false;
  const category = resource.kind;
  const access =
    resource.access?.mode ??
    state.governance?.find((entry) => entry.projectId === project.id)?.catalog
      .access[category]?.mode ??
    (project.role === "owner" || !project.governed ? "publish" : "read");
  if (project.rolePolicies)
    return (
      project.role === "owner" ||
      (project.role === "admin" && access === "publish")
    );
  return (
    access === "publish" &&
    (resource.kind !== "session" || resource.owner === state.user)
  );
}

export function ResourceMenuProvider({
  resources,
  onOpenHandoffs,
  children,
  ...props
}: Omit<
  ResourceMenuContextValue,
  | "isCurrent"
  | "request"
  | "reviewUpload"
  | "sharedArtifact"
  | "browserHandoffOrigin"
  | "privateCloud"
  | "teamCompactSessions"
> & {
  resources: ProjectResource[];
  onOpenHandoffs?: () => void;
  children: React.ReactNode;
}) {
  const queryClient = useContext(QueryClientContext);
  const workspaceScope = useWorkspaceScope();
  const markConversationStale = useCallback(
    (resourceId: string) => {
      if (!queryClient) return;
      void SessionMessagesQuery.markConversationStale(
        queryClient,
        workspaceScope,
        resourceId,
      );
    },
    [queryClient, workspaceScope],
  );
  const currentResources = useRef(resources);
  currentResources.current = resources;
  const scope = useRef(props.scope);
  scope.current = props.scope;
  const active = useRef(true);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  const account = props.state.user;
  const service = props.state.config?.apiUrl;
  const cloud = props.state.config?.mode !== "self-hosted";
  const online = props.state.sync?.online;
  const [capabilities, setCapabilities] = useState<{
    account: string;
    service: string;
    publicLinkOrigin: string | null;
    browserHandoffOrigin: string | null;
    privateCloud: boolean;
    teamCompactSessions: boolean;
    browserHandoffSkills: boolean;
    browserHandoffProjects: boolean;
  } | null>(null);
  useEffect(() => {
    if (!account || !service) {
      setCapabilities(null);
      return;
    }
    let active = true;
    void invoke<{
      artifactLibrary?: number;
      browserHandoffs?: number;
      privateCloud?: number;
      teamCompactSessions?: number;
      browserHandoffSkills?: number;
      browserHandoffProjects?: number;
      auth?: { browserOrigin?: string };
    }>("auth_capabilities", { apiUrl: service })
      .then((instance) => {
        if (!active) return;
        const origin =
          typeof instance?.auth?.browserOrigin === "string"
            ? instance.auth.browserOrigin
            : null;
        setCapabilities({
          account,
          service,
          publicLinkOrigin:
            cloud && instance?.artifactLibrary === 1 ? origin : null,
          browserHandoffOrigin: instance?.browserHandoffs === 1 ? origin : null,
          privateCloud: instance?.privateCloud === 1,
          teamCompactSessions: instance?.teamCompactSessions === 1,
          browserHandoffSkills: instance?.browserHandoffSkills === 1,
          browserHandoffProjects: instance?.browserHandoffProjects === 1,
        });
      })
      .catch(() => {});
    return () => {
      active = false;
    };
  }, [account, service, cloud, online]);
  const currentCapabilities =
    capabilities?.account === account && capabilities?.service === service
      ? capabilities
      : null;
  const publicLinkOrigin = cloud
    ? (currentCapabilities?.publicLinkOrigin ?? null)
    : null;
  const browserHandoffOrigin =
    currentCapabilities?.browserHandoffOrigin ?? null;
  const sharedArtifacts = useMemo(
    () =>
      new Map(
        publicLinkOrigin
          ? props.state.resources
              .filter(
                (item) =>
                  item.kind !== "memory" && !item.deleted && item.revision > 0,
              )
              .map((item) => [resourceKey(item), item])
          : [],
      ),
    [publicLinkOrigin, props.state.resources],
  );
  const sharedArtifact = (resource: ProjectResource) => {
    if (resource.local || resource.deleted) return;
    const item = sharedArtifacts.get(resourceKey(resource));
    if (item?.revision === (resource.sharedRevision ?? resource.revision))
      return item;
  };
  const [request, setRequest] = useState<
    | {
        kind: "retry-upload";
        upload: Snapshot["outbox"][number];
        scope: string;
      }
    | {
        kind: Exclude<ResourceRequest, "retry-upload">;
        resource: ProjectResource;
        sessionSelection?: SessionSnapshotSelection | null;
        handoffSelection?: HandoffSessionSelection | null;
        returnFocus?: () => HTMLElement | null;
        scope: string;
      }
    | null
  >(null);
  useEffect(() => {
    setRequest(null);
  }, [props.scope]);
  const requestedArtifact =
    request?.kind === "public-link"
      ? sharedArtifact(request.resource)
      : undefined;
  const handoffProject =
    request?.kind === "browser-handoff" &&
    currentCapabilities?.browserHandoffProjects
      ? props.state.projects.find(
          (project) =>
            project.id === request.resource.projectId &&
            !inactiveReason(project),
        )
      : undefined;
  const isCurrent = (resource: ProjectResource) =>
    active.current &&
    scope.current === props.scope &&
    currentResources.current.some(
      (item) => !item.deleted && identity(item) === identity(resource),
    );
  const hasHandoffSession = (resource: ProjectResource) =>
    active.current &&
    scope.current === props.scope &&
    currentResources.current.some(
      (item) =>
        !item.deleted &&
        Boolean(item.oversizedLocalSession) ===
          Boolean(resource.oversizedLocalSession) &&
        item.projectId === resource.projectId &&
        item.resourceId === resource.resourceId,
    );
  const context: ResourceMenuContextValue = {
    ...props,
    browserHandoffOrigin,
    privateCloud: currentCapabilities?.privateCloud ?? false,
    teamCompactSessions: currentCapabilities?.teamCompactSessions ?? false,
    isCurrent,
    sharedArtifact,
    request: (kind, resource, options) => {
      if (
        (kind === "share" && resource.oversizedLocalSession) ||
        (kind === "browser-handoff"
          ? !hasHandoffSession(resource) ||
            (resource.oversizedLocalSession &&
              !options?.handoffSelection?.localContentRevision)
          : !isCurrent(resource))
      )
        return;
      const upload = props.state.outbox.find(
        (entry) =>
          entry.reviewable &&
          entry.project === resource.projectId &&
          entry.resourceId === resource.resourceId &&
          (!options?.uploadId || entry.id === options.uploadId),
      );
      if (kind === "retry-upload") {
        if (upload) setRequest({ kind, upload, scope: props.scope });
      } else if (kind === "public-link") {
        const artifact = sharedArtifact(resource);
        if (artifact)
          setRequest({ kind, resource: artifact, scope: props.scope });
      } else
        setRequest({
          kind,
          resource,
          scope: props.scope,
          sessionSelection: options?.sessionSelection,
          handoffSelection: options?.handoffSelection,
          returnFocus: options?.returnFocus,
        });
    },
    reviewUpload: (uploadId) => {
      const upload = props.state.outbox.find(
        (entry) =>
          entry.id === uploadId && entry.reviewable && entry.resourceId,
      );
      if (upload)
        setRequest({ kind: "retry-upload", upload, scope: props.scope });
    },
  };
  return (
    <ResourceMenuContext.Provider value={context}>
      {children}
      {request &&
        request.scope === props.scope &&
        (request.kind === "retry-upload" ? (
          <QueuedUploadReview
            key={`${props.scope}:upload:${request.upload.id}`}
            input={{
              accountId: props.state.user,
              serviceOrigin: props.state.config?.apiUrl,
              projectId: request.upload.project,
              resourceId: request.upload.resourceId!,
              uploadId: request.upload.id,
            }}
            title={request.upload.title ?? "Queued upload"}
            consumer={isConsumer(
              props.state.projects.find(
                (project) => project.id === request.upload.project,
              ),
            )}
            stale={
              !props.state.outbox.some(
                (upload) =>
                  upload.id === request.upload.id && upload.reviewable,
              )
            }
            parentBusy={props.busy}
            onClose={() => setRequest(null)}
            onRefresh={props.onRefresh}
            onNotice={props.onNotice}
          />
        ) : request.kind === "launch" ? (
          <SessionLaunchDialog
            key={`${props.scope}:launch:${identity(request.resource)}`}
            resource={request.resource}
            sessionSelection={request.sessionSelection}
            context={context}
            onClose={() => setRequest(null)}
          />
        ) : request.kind === "public-link" ? (
          <ArtifactLinkDialog
            key={identity(request.resource)}
            resource={request.resource}
            accountId={account}
            serviceOrigin={service}
            linkOrigin={publicLinkOrigin}
            stale={
              !requestedArtifact ||
              identity(requestedArtifact) !== identity(request.resource)
            }
            onClose={() => setRequest(null)}
            onCloseAutoFocus={(event) =>
              restoreResourceFocus(event, request.resource.resourceId)
            }
          />
        ) : request.kind === "browser-handoff" ? (
          <BrowserHandoffDialog
            key={`${props.scope}:browser-handoff:${request.resource.projectId}/${request.resource.resourceId}`}
            resource={request.resource}
            accountId={account}
            serviceOrigin={service}
            sessionSelection={request.handoffSelection ?? undefined}
            linkOrigin={browserHandoffOrigin}
            supportsSkills={currentCapabilities?.browserHandoffSkills ?? false}
            project={handoffProject}
            stale={!hasHandoffSession(request.resource)}
            onConversationStale={markConversationStale}
            onOpenHandoffs={onOpenHandoffs}
            onClose={() => setRequest(null)}
            onCloseAutoFocus={(event) =>
              restoreHandoffFocus(
                event,
                request.resource.resourceId,
                request.returnFocus,
              )
            }
          />
        ) : request.kind === "private-cloud" ? (
          <PrivateCloudDialog
            key={identity(request.resource)}
            resource={request.resource}
            accountId={account}
            serviceOrigin={service}
            stale={!isCurrent(request.resource)}
            savingOff={
              props.state.projects.find(
                (project) => project.id === request.resource.projectId,
              )?.privateSaving === false
            }
            onRefresh={() => void props.onRefresh()}
            onClose={() => setRequest(null)}
            onCloseAutoFocus={(event) =>
              restoreResourceFocus(event, request.resource.resourceId)
            }
          />
        ) : request.kind === "share" ? (
          <ShareDialog
            key={`${props.scope}:share:${identity(request.resource)}`}
            resource={request.resource}
            context={context}
            onClose={() => setRequest(null)}
            onCloseAutoFocus={(event) =>
              restoreResourceFocus(event, request.resource.resourceId)
            }
          />
        ) : (
          <ResourceCommandDialog
            key={`${props.scope}:${request.kind}:${identity(request.resource)}`}
            resource={request.resource}
            context={context}
            onClose={() => setRequest(null)}
          />
        ))}
    </ResourceMenuContext.Provider>
  );
}

export function useQueuedUploadReview() {
  return useContext(ResourceMenuContext)?.reviewUpload;
}

export function useBrowserHandoff() {
  const context = useContext(ResourceMenuContext);
  const available = Boolean(context?.browserHandoffOrigin);
  return {
    available,
    open: (
      resource: ProjectResource,
      handoffSelection?: HandoffSessionSelection,
      returnFocus?: () => HTMLElement | null,
    ) => {
      if (
        context?.browserHandoffOrigin &&
        resource.kind === "session" &&
        !resource.deleted
      )
        context.request("browser-handoff", resource, {
          handoffSelection,
          returnFocus,
        });
    },
  };
}

const localPaths = (
  context: ResourceMenuContextValue | null,
  scope: string,
  resource: ProjectResource,
) => {
  const project = context?.state.projects.find(
    (item) => item.id === resource.projectId,
  );
  const folder =
    (project && sourcePath(project, resource.sourceId)) || undefined;
  return {
    folder,
    queryKey: [
      "local-paths",
      scope,
      resource.projectId,
      resource.resourceId,
      resource.hash,
      folder,
    ],
    queryFn: async () =>
      (
        await invoke<{ paths: string[] }>("resource_command", {
          action: "paths",
          input: {
            accountId: context?.state.user,
            serviceOrigin: context?.state.config?.apiUrl,
            projectId: resource.projectId,
            resourceId: resource.resourceId,
          },
        })
      ).paths,
  };
};

/**
 * Where an item lives on this Mac: its repository folder, and, when asked
 * for, the files Copy local path reports. Neither exists off this Mac.
 */
export function useLocalLocation(resource: ProjectResource, files: boolean) {
  const context = useContext(ResourceMenuContext);
  const scope = useWorkspaceScope();
  const { folder, ...query } = localPaths(context, scope, resource);
  const { data } = useQuery({ ...query, enabled: files && Boolean(folder) });
  return { folder, files: data };
}

export function useRowIntent() {
  const context = useContext(ResourceMenuContext);
  const scope = useWorkspaceScope();
  const client = useContext(QueryClientContext);
  return (resource: ProjectResource) => {
    void import("../reader/resource-detail.js");
    if (!client) return;
    if (resource.kind === "session")
      return void SessionMessagesQuery.prefetch(client, scope, resource);
    const { folder, ...paths } = localPaths(context, scope, resource);
    if (folder && resource.kind !== "skill")
      void client.query(paths).catch(() => {});
    void client
      .query(resourceInspection(scope, context?.state.deviceId, resource))
      .catch(() => {});
  };
}

export function resourceViewMenuActions(
  view: ResourceView,
  session: boolean,
): ItemMenuAction[] {
  const items: ItemMenuAction[] = [];
  if (!session && view.changes)
    items.push({
      id: "show-content",
      label: "Show content",
      icon: FileTextIcon,
      onSelect: () => view.setChanges(false),
    });
  if (session ? !view.fullTranscript : view.canRenderMarkdown && !view.changes)
    items.push({
      id: "markdown",
      label: view.rawMarkdown ? "Show formatted" : "Show Markdown",
      icon: view.rawMarkdown ? BookOpenIcon : MarkdownMarkIcon,
      onSelect: () => view.setRawMarkdown((value) => !value),
    });
  return items;
}

const actionGroups: Record<string, string> = {
  share: "share",
  "private-cloud": "share",
  "browser-handoff": "share",
  "public-link": "share",
  "review-incoming": "review",
  "review-outgoing": "review",
  "review-instructions": "review",
  "review-upload": "review",
  delete: "remove",
};

function ResourceMenuTarget({
  resource,
  file,
  sessionSelection,
  handoffSelection = sessionSelection,
  extraActions = [],
  returnFocus,
  children,
}: {
  resource: ProjectResource;
  file?: string;
  sessionSelection?: SessionSnapshotSelection | null;
  handoffSelection?: HandoffSessionSelection | null;
  extraActions?: ItemMenuAction[];
  returnFocus?: () => HTMLElement | null;
  children: (actions: ItemMenuAction[]) => React.ReactNode;
}) {
  const context = useContext(ResourceMenuContext)!;
  const project = context.state.projects.find(
    (item) => item.id === resource.projectId,
  );
  const actions = useResourceActions({
    act: context.act,
    resource,
    user: context.state.user,
    onNotice: context.onNotice,
    scope: context.scope,
    sessionSelection,
  });
  if (!project) return children([]);
  const shared = !resource.local && resource.revision > 0;
  const oversized = Boolean(resource.oversizedLocalSession);
  const connected = Boolean(sourcePath(project, resource.sourceId));
  const selectedFile =
    file ??
    (resource.kind === "skill" ? "SKILL.md" : (resource.files[0]?.path ?? ""));
  const input = {
    accountId: context.state.user,
    serviceOrigin: context.state.config?.apiUrl,
    projectId: project.id,
    resourceId: resource.resourceId,
  };
  const copy = (
    load: () => Promise<string>,
    successTitle: string,
    event?: "resource_path_copied" | "session_prompt_copied",
  ) => {
    const record = productAction();
    void context.act(
      async () => {
        const text = await load();
        if (!context.isCurrent(resource))
          throw new Error("This item changed. Open its actions again.");
        await navigator.clipboard.writeText(text);
        if (event) record(event);
      },
      { successTitle, errorTitle: "Couldn’t copy", retryable: true },
    );
  };
  const review = skillReviewState(resource, context.state, project);
  const queuedUpload = context.state.outbox.find(
    (entry) =>
      entry.reviewable &&
      entry.project === resource.projectId &&
      entry.resourceId === resource.resourceId,
  );
  const items: ItemMenuAction[] = [
    {
      id: "open",
      label: "Open",
      icon: BookOpenIcon,
      onSelect: () => context.onOpen(resource),
    },
  ];
  if (
    !oversized &&
    !isConsumer(project) &&
    (resource.local || resource.localChanges) &&
    resource.sharing !== "queued" &&
    resource.sharing !== "approval" &&
    (resource.kind === "skill" || resource.owner === context.state.user)
  )
    items.push({
      id: "share",
      icon: UploadIcon,
      label: "Share with team…",
      disabled: context.busy || !connected,
      reason: !connected
        ? "Connect this repository on this Mac first"
        : undefined,
      onSelect: () => context.request("share", resource),
    });
  if (resource.kind === "session") {
    if (!oversized && sessionTool(resource.source))
      items.push({
        id: "launch",
        icon: GitForkIcon,
        label:
          resource.source === "antigravity"
            ? "Start in Antigravity…"
            : "Continue or fork in…",
        disabled: context.busy,
        onSelect: () =>
          context.request("launch", resource, { sessionSelection }),
      });
    if (!oversized && sessionSelection !== null)
      items.push({
        id: "prompt",
        icon: CopyIcon,
        label: "Copy session prompt",
        disabled: context.busy,
        onSelect: () =>
          copy(
            actions.sessionPrompt,
            "Session prompt copied",
            "session_prompt_copied",
          ),
      });
    if (!oversized && shared && !resource.localChanges && !isConsumer(project))
      items.push({
        id: "copy",
        label: "Create copy",
        icon: FilesIcon,
        disabled: context.busy,
        onSelect: () => void actions.sessionAction("copy"),
      });
  } else {
    items.push({
      id: "editor",
      icon: CodeIcon,
      label: "Open in editor",
      disabled: context.busy || !connected,
      reason: !connected
        ? "Connect this repository on this Mac first"
        : undefined,
      onSelect: () => void actions.openEditor(selectedFile),
    });
    items.push({
      id: "content",
      icon: CopyIcon,
      label: resource.kind === "skill" ? "Copy file content" : "Copy content",
      disabled: context.busy,
      onSelect: () =>
        copy(async () => {
          const result = await invoke<{ content: string | null }>(
            "inspect_resource",
            { id: resource.resourceId, file: selectedFile, conflictId: null },
          );
          if (result.content === null)
            throw new Error("This file has no text preview.");
          return result.content;
        }, "Content copied"),
    });
    if (shared && !resource.localChanges)
      items.push({
        id: "compare",
        icon: GitCompareIcon,
        label: "Compare with previous revision",
        onSelect: () => context.onOpen(resource, "changes"),
      });
  }
  if (shared)
    items.push({
      id: "link",
      icon: LinkIcon,
      label:
        oversized || resource.localChanges
          ? "Copy shared snapshot link"
          : "Copy link",
      onSelect: () =>
        copy(
          () =>
            Promise.resolve(
              `orka://project/${project.id}/${resource.resourceId}`,
            ),
          "Link copied",
        ),
    });
  const artifact = context.sharedArtifact(resource);
  if (
    artifact &&
    (project.role === "owner" || artifact.owner === context.state.user)
  )
    items.push({
      id: "public-link",
      icon: LinkIcon,
      label: "Manage public link…",
      disabled: context.busy,
      onSelect: () => context.request("public-link", resource),
    });
  const secondary: ItemMenuAction[] = [];
  if (connected && !oversized) {
    secondary.push({
      id: "reveal",
      icon: FolderIcon,
      label: fileManagerAction(context.state.platform),
      disabled: context.busy,
      onSelect: () =>
        void context.act(
          () => invoke("resource_command", { action: "reveal", input }),
          { errorTitle: "Couldn’t show this item in Finder" },
        ),
    });
    secondary.push({
      id: "path",
      icon: CopyIcon,
      label: "Copy local path",
      disabled: context.busy,
      onSelect: () =>
        copy(
          async () =>
            (
              await invoke<{ paths: string[] }>("resource_command", {
                action: "paths",
                input,
              })
            ).paths.join("\n"),
          "Local path copied",
          "resource_path_copied",
        ),
    });
  }
  if (queuedUpload)
    items.push({
      id: "review-upload",
      icon: EyeIcon,
      label: "Review queued upload…",
      disabled: context.busy,
      onSelect: () =>
        context.request("retry-upload", resource, {
          uploadId: queuedUpload.id,
        }),
    });
  if (review.incoming)
    secondary.push({
      id: "review-incoming",
      icon: EyeIcon,
      label: "Review local update…",
      onSelect: () => context.onReview(resource, "incoming"),
    });
  if (review.outgoing)
    secondary.push({
      id: "review-outgoing",
      icon: EyeIcon,
      label: "Review local edits…",
      onSelect: () => context.onReview(resource, "outgoing"),
    });
  if (
    resource.kind === "memory" &&
    shared &&
    project.governed &&
    resource.logicalPath.startsWith("instructions/")
  )
    secondary.push({
      id: "review-instructions",
      icon: EyeIcon,
      label: "Review local update…",
      onSelect: () => context.onReview(resource, "incoming"),
    });
  if (!oversized && resource.kind !== "memory" && sessionSelection !== null)
    secondary.unshift({
      id: "export",
      icon: DownloadIcon,
      label:
        resource.kind === "session"
          ? "Download session (.zip)…"
          : "Export ZIP…",
      disabled: context.busy,
      onSelect: () => void actions.exportZip(sessionSelection ?? undefined),
    });
  if (
    resource.kind === "session" &&
    (!oversized || Boolean(handoffSelection?.localContentRevision)) &&
    !resource.deleted &&
    handoffSelection !== null &&
    context.browserHandoffOrigin
  )
    secondary.unshift({
      id: "browser-handoff",
      icon: Share2Icon,
      label: "Share handoff link…",
      disabled: context.busy,
      onSelect: () =>
        context.request("browser-handoff", resource, {
          handoffSelection,
          returnFocus,
        }),
    });
  if (
    context.privateCloud &&
    !resource.deleted &&
    !oversized &&
    resource.owner === context.state.user
  ) {
    const off = project.privateSaving === false;
    items.push({
      id: "private-cloud",
      icon: CloudIcon,
      label: shared ? "Save a private copy…" : "Save as Only me…",
      disabled: context.busy || off,
      reason: off
        ? "The Owner turned off Only me saves for this project"
        : undefined,
      onSelect: () => context.request("private-cloud", resource),
    });
  }
  const configureAction = (item: ItemMenuAction): ItemMenuAction => ({
    ...item,
    group: actionGroups[item.id] ?? "item",
    restoreFocus: ![
      "open",
      "compare",
      "launch",
      "share",
      "private-cloud",
      "browser-handoff",
      "public-link",
      "delete",
      "review-incoming",
      "review-upload",
      "review-outgoing",
      "review-instructions",
    ].includes(item.id),
  });
  const primary = [...items.map(configureAction), ...extraActions];
  if (secondary.length)
    primary.push({
      id: "more",
      label: "More actions",
      icon: EllipsisIcon,
      group: "more",
      children: secondary.map(configureAction),
      onSelect: () => {},
    });
  if (canDeleteSharedResource(resource, project, context.state))
    primary.push({
      id: "delete",
      icon: TrashIcon,
      label:
        resource.kind === "session"
          ? "Remove from history…"
          : `Delete shared ${resource.kind}…`,
      danger: true,
      group: "remove",
      restoreFocus: false,
      disabled: context.busy,
      onSelect: () => context.request("delete", resource),
    });
  return children(primary);
}

const flatten = (actions: ItemMenuAction[]) =>
  actions.flatMap((action) =>
    action.id === "more" && action.children ? action.children : [action],
  );

export function ResourceItemMenu({
  resource,
  file,
  sessionSelection,
  handoffSelection,
  extraActions,
  flat = false,
  onOpenChange,
  children,
}: {
  resource: ProjectResource;
  file?: string;
  sessionSelection?: SessionSnapshotSelection | null;
  handoffSelection?: HandoffSessionSelection | null;
  extraActions?: ItemMenuAction[];
  flat?: boolean;
  onOpenChange?: (open: boolean) => void;
  children: (actions: ItemMenuAction[]) => React.ReactElement;
}) {
  const context = useContext(ResourceMenuContext);
  if (!context) return children([]);
  return (
    <ResourceMenuTarget
      resource={resource}
      file={file}
      sessionSelection={sessionSelection}
      handoffSelection={handoffSelection}
      extraActions={extraActions}
    >
      {(nested) => {
        const actions = flat ? flatten(nested) : nested;
        return (
          <ItemContextMenu
            actions={actions}
            label={`${resource.kind} actions`}
            onOpenChange={onOpenChange}
          >
            {children(actions)}
          </ItemContextMenu>
        );
      }}
    </ResourceMenuTarget>
  );
}

export function ResourceMenuButton({
  resource,
  file,
  sessionSelection,
  handoffSelection,
  extraActions,
  label = "More resource actions",
}: {
  resource: ProjectResource;
  file?: string;
  sessionSelection?: SessionSnapshotSelection | null;
  handoffSelection?: HandoffSessionSelection | null;
  extraActions?: ItemMenuAction[];
  label?: string;
}) {
  const context = useContext(ResourceMenuContext);
  const triggerRef = useRef<HTMLButtonElement>(null);
  if (!context) return null;
  return (
    <ResourceMenuTarget
      resource={resource}
      file={file}
      sessionSelection={sessionSelection}
      handoffSelection={handoffSelection}
      extraActions={extraActions}
      returnFocus={() => triggerRef.current}
    >
      {(actions) => (
        <ItemMenuButton
          actions={actions}
          label={label}
          disabled={context.busy}
          triggerRef={triggerRef}
        />
      )}
    </ResourceMenuTarget>
  );
}

function restoreHandoffFocus(
  event: Event,
  resourceId: string,
  returnFocus?: () => HTMLElement | null,
) {
  const opener = returnFocus?.();
  if (opener && opener.isConnected && !opener.hasAttribute("disabled")) {
    event.preventDefault();
    opener.focus();
    return;
  }
  restoreResourceFocus(event, resourceId);
}

function restoreResourceFocus(event: Event, resourceId: string) {
  if (typeof globalThis.CSS?.escape !== "function") return;
  const target = document.querySelector<HTMLElement>(
    `button[data-resource-id="${globalThis.CSS.escape(resourceId)}"]`,
  );
  if (!target) return;
  event.preventDefault();
  target.focus();
}

function SessionLaunchDialog({
  resource,
  sessionSelection,
  context,
  onClose,
}: {
  resource: ProjectResource;
  sessionSelection?: SessionSnapshotSelection | null;
  context: ResourceMenuContextValue;
  onClose: () => void;
}) {
  const title =
    resource.source === "antigravity"
      ? "Start in Antigravity"
      : "Continue or fork session";
  const project = context.state.projects.find(
    (item) => item.id === resource.projectId,
  );
  const stale = !context.isCurrent(resource) || !project;
  const actions = useResourceActions({
    act: context.act,
    resource,
    user: context.state.user,
    onNotice: context.onNotice,
    scope: context.scope,
    sessionSelection,
  });
  return (
    <Modal
      title={title}
      size="compact"
      className="session-launch-dialog"
      closeLabel="Close session launcher"
      closeDisabled={context.busy}
      onClose={() => {
        if (!context.busy) onClose();
      }}
      onCloseAutoFocus={(event) =>
        restoreResourceFocus(event, resource.resourceId)
      }
      footer={
        project && (
          <SessionLauncher
            resource={resource}
            project={project}
            scope={context.scope}
            busy={context.busy || stale}
            actions={actions}
            sessionSelection={sessionSelection}
            onError={context.onError}
          />
        )
      }
    >
      <p className="session-launch-title" title={resource.title}>
        {resource.title}
      </p>
      {stale && (
        <p className="session-launch-alert" role="alert">
          This session or account changed. Reopen the launcher from the
          session’s actions.
        </p>
      )}
    </Modal>
  );
}

interface CommandPreview {
  previewToken: string;
  title: string;
  kind: string;
  note: string;
  files?: { path: string; size: number }[];
  totalBytes?: number;
  paths?: string[];
}

function ResourceCommandDialog({
  resource,
  context,
  onClose,
}: {
  resource: ProjectResource;
  context: ResourceMenuContextValue;
  onClose: () => void;
}) {
  const project = context.state.projects.find(
    (item) => item.id === resource.projectId,
  );
  const [preview, setPreview] = useState<CommandPreview | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [progress, setProgress] = useState<SyncProgress | null>(null);
  const [attempt, setAttempt] = useState(0);
  const active = useRef(true);
  const workspace = useRef<HTMLDivElement>(null);
  const stale = !context.isCurrent(resource) || !project;
  const current = useRef(true);
  current.current = !stale;
  const input = {
    accountId: context.state.user,
    serviceOrigin: context.state.config?.apiUrl,
    projectId: resource.projectId,
    resourceId: resource.resourceId,
  };
  const accountId = context.state.user;
  const serviceOrigin = context.state.config?.apiUrl;
  const projectId = resource.projectId;
  const resourceId = resource.resourceId;
  useLayoutEffect(() => {
    if (workspace.current) workspace.current.scrollTop = 0;
  }, [loading, busy, error, stale]);
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  useEffect(() => {
    let canceled = false;
    setLoading(true);
    setError("");
    setPreview(null);
    setProgress({ label: "Preparing deletion for review…" });
    const onProgress = new Channel<SyncProgress>((value) => {
      if (!canceled && active.current && current.current) setProgress(value);
    });
    void invoke<CommandPreview>("resource_command", {
      action: "preview-delete",
      input: { accountId, serviceOrigin, projectId, resourceId },
      onProgress,
    })
      .then((result) => {
        if (!canceled) setPreview(result);
      })
      .catch((failure: unknown) => {
        if (!canceled) setError(String(failure));
      })
      .finally(() => {
        if (!canceled) {
          canceled = true;
          setLoading(false);
        }
      });
    return () => {
      canceled = true;
    };
  }, [attempt, accountId, serviceOrigin, projectId, resourceId]);
  const submit = async () => {
    if (busy || !preview || stale) return;
    const record = productAction();
    setBusy(true);
    setError("");
    setProgress({ label: "Confirming shared deletion…" });
    let finished = false;
    const onProgress = new Channel<SyncProgress>((value) => {
      if (!finished && active.current && current.current) setProgress(value);
    });
    try {
      const result = await invoke<{ status: string }>("resource_command", {
        action: "delete",
        input: { ...input, previewToken: preview.previewToken },
        onProgress,
      });
      if (result.status === "deleted") record("resource_deleted");
      if (!active.current) return;
      if (result.status !== "deleted") {
        setError(
          "The item changed before it could be deleted. Review the latest version and try again.",
        );
        return;
      }
      context.onNotice(
        isSnapshotSession(resource)
          ? `Snapshot removed from shared history. The ${sourceName(resource.source)} ${resource.source === "antigravity" ? "conversation" : "session"} on its Mac is unchanged.`
          : "Shared item deleted. Local copies follow sync and review rules.",
      );
      finished = true;
      setProgress({ label: "Refreshing project…" });
      await context.onRefresh();
      if (active.current) onClose();
    } catch (failure) {
      if (active.current) setError(String(failure));
    } finally {
      finished = true;
      if (active.current) setBusy(false);
    }
  };
  const title =
    resource.kind === "session"
      ? "Remove from history"
      : `Delete shared ${resource.kind}`;
  const total = progress?.total;
  const completed =
    total && total > 0 && progress?.completed !== undefined
      ? Math.min(total, Math.max(0, progress.completed))
      : null;
  const percentage =
    completed !== null && total ? (completed / total) * 100 : null;
  const progressCount =
    completed !== null && total
      ? `${completed} of ${total}`
      : progress?.completed
        ? `${progress.completed} checked`
        : undefined;
  return (
    <Modal
      title={title}
      size="compact"
      closeDisabled={busy}
      onClose={() => {
        if (!busy) onClose();
      }}
      className="resource-command-dialog"
      onCloseAutoFocus={(event) =>
        restoreResourceFocus(event, resource.resourceId)
      }
      footer={
        <>
          {error && !preview && (
            <Button
              size="sm"
              className="resource-command-retry"
              disabled={busy || loading || stale}
              onClick={() => setAttempt((value) => value + 1)}
            >
              Try again
            </Button>
          )}
          <Button
            size="sm"
            variant="tertiary"
            disabled={busy}
            onClick={onClose}
          >
            Cancel
          </Button>
          <Button
            size="sm"
            className="resource-command-confirm management-danger"
            disabled={busy || context.busy || loading || !preview || stale}
            onClick={() => void submit()}
          >
            <span className="resource-command-button-size" aria-hidden="true">
              Confirm deletion
            </span>
            <span>{busy ? "Working…" : "Confirm deletion"}</span>
          </Button>
        </>
      }
    >
      <section className="resource-command-item" aria-label="Selected item">
        <Icon icon={FileIcon} size="sm" variant="secondary" />
        <div>
          <span className="resource-command-kind">{resource.kind}</span>
          <p title={preview?.title ?? resource.title}>
            {preview?.title ?? resource.title}
          </p>
        </div>
      </section>
      <div
        className="resource-command-workspace"
        ref={workspace}
        role="region"
        aria-label="Review details"
        tabIndex={0}
      >
        {stale && (
          <p role="alert">
            This item or account changed. Close this review and open the item’s
            actions again.
          </p>
        )}
        {error && <p role="alert">{error}</p>}
        {(loading || busy) && !stale && progress ? (
          <section
            className="resource-command-progress"
            aria-label="Item action progress"
          >
            <div
              className="resource-command-progress-status"
              role="status"
              aria-live="polite"
              aria-atomic="true"
            >
              <Icon
                icon={RefreshCwIcon}
                size="sm"
                className="sync-activity-icon"
              />
              <div>
                <strong title={progress.label}>{progress.label}</strong>
                {progress.detail && (
                  <p title={progress.detail}>{progress.detail}</p>
                )}
              </div>
              <span
                className="resource-command-progress-count"
                title={progressCount}
              >
                {progressCount}
              </span>
            </div>
            <div
              className="resource-command-progress-track"
              data-indeterminate={percentage === null || undefined}
              role="progressbar"
              aria-label={progress.label}
              aria-valuemin={0}
              aria-valuemax={
                completed === null ? undefined : (total ?? undefined)
              }
              aria-valuenow={completed ?? undefined}
              aria-valuetext={progressCount}
            >
              <span
                style={
                  percentage === null ? undefined : { width: `${percentage}%` }
                }
              />
            </div>
          </section>
        ) : (
          <>
            {preview?.files && (
              <section
                className="resource-command-manifest"
                aria-label="Snapshot contents"
              >
                <div className="resource-command-manifest-heading">
                  <h3>Snapshot files</h3>
                  <span>
                    {preview.files.length}{" "}
                    {preview.files.length === 1 ? "file" : "files"} ·{" "}
                    {fileSize(
                      preview.totalBytes ??
                        preview.files.reduce(
                          (bytes, file) => bytes + file.size,
                          0,
                        ),
                    )}
                  </span>
                </div>
                <ul
                  className="resource-command-files"
                  aria-label="Snapshot files"
                  tabIndex={0}
                >
                  {preview.files.map((file) => (
                    <li key={file.path}>
                      <Icon icon={FileIcon} size="xs" variant="secondary" />
                      <span
                        className="resource-command-filename"
                        title={file.path}
                      >
                        {file.path}
                      </span>
                      <span
                        className="resource-command-filesize"
                        title={`${file.size.toLocaleString()} bytes`}
                      >
                        {fileSize(file.size)}
                      </span>
                    </li>
                  ))}
                </ul>
              </section>
            )}
            {!!preview?.paths?.length && (
              <section
                className="resource-command-paths"
                aria-label="Local copies affected"
              >
                <h3>Local copies affected</h3>
                <ul tabIndex={0}>
                  {preview.paths.map((path) => (
                    <li key={path}>{path}</li>
                  ))}
                </ul>
              </section>
            )}
          </>
        )}
        {preview?.note && (
          <p className="resource-command-note">{preview.note}</p>
        )}
      </div>
    </Modal>
  );
}
