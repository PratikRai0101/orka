import {
  CircleAlertIcon,
  ActivityIcon,
  ClockIcon,
  CloudOffIcon,
  FileIcon,
  FolderIcon,
  GitCompareIcon,
  LaptopIcon,
  LayersIcon,
  LockIcon,
  MessagesSquareIcon,
  RefreshCwIcon,
  ScrollTextIcon,
  ShieldCheckIcon,
  TriangleAlertIcon,
  UsersIcon,
} from "lucide-react";
import React, { useEffect, useRef, useState } from "react";
import { Channel } from "@tauri-apps/api/core";
import {
  policyClass,
  type AccessMode,
  type ReviewRequest,
} from "@portable/protocol";
import type { ProjectResource, Snapshot, SyncProgress } from "../../types.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { productAction } from "../platform/desktop-usage.js";
import { Icon } from "../ui/icon.js";
import type { IconGlyph } from "../ui/icons.js";
import { Modal } from "../ui/modal.js";
import { Switch } from "../ui/switch.js";
import { invoke } from "../platform/product-command.js";
import { useToasts, type ToastInput } from "../ui/toasts.js";
import {
  shareReviewOutcomes,
  shareStatus,
  type ShareAction,
  type ShareIcon,
  type SharePhase,
} from "./share-status.js";
import type { ReviewsView } from "./reviews-page.js";
import { isConsumer } from "../access/knowledge-roles.js";
import { writeError } from "../sync/sync-issues.js";
import "./share-dialog.css";

export const resourceKindIcons: Record<ProjectResource["kind"], IconGlyph> = {
  memory: LayersIcon,
  plan: ScrollTextIcon,
  session: MessagesSquareIcon,
  skill: FileIcon,
};

const statusIcons: Record<Exclude<ShareIcon, "loader">, IconGlyph> = {
  laptop: LaptopIcon,
  shield: ShieldCheckIcon,
  refresh: RefreshCwIcon,
  lock: LockIcon,
  warning: TriangleAlertIcon,
  file: CircleAlertIcon,
  clock: ClockIcon,
  compare: GitCompareIcon,
  "cloud-off": CloudOffIcon,
};

const kindNames: Record<ProjectResource["kind"], string> = {
  memory: "Memory",
  plan: "Plan",
  session: "Session",
  skill: "Skill",
};

const shareEvents = {
  memory: "memory_shared",
  skill: "skill_shared",
  plan: "plan_shared",
  session: "session_shared",
} as const;

interface SharePreview {
  previewToken: string;
  title: string;
  expiresAt?: number;
  files?: { path: string; size: number }[];
  totalBytes?: number;
  baseRevision?: number;
  publicationMode?: AccessMode | null;
  note?: string;
  compactSession?: boolean;
  piScope?: { entries: number; offBranchEntries: number };
}

export interface ShareDialogContext {
  state: Snapshot;
  busy: boolean;
  teamCompactSessions?: boolean;
  isCurrent: (resource: ProjectResource) => boolean;
  onRefresh: () => Promise<Snapshot | undefined>;
  onOpen: (resource: ProjectResource, target: { conflictId: string }) => void;
  onOpenRequests: (projectId: string, view: ReviewsView) => void;
}

export function fileSize(bytes: number) {
  for (const [size, unit] of [
    [1e9, "GB"],
    [1e6, "MB"],
    [1e3, "KB"],
    [1, "B"],
  ] as const) {
    if (bytes >= size || size === 1)
      return `${(bytes / size).toLocaleString(undefined, { maximumFractionDigits: size === 1 ? 0 : 1 })} ${unit}`;
  }
}

const shareNotices = {
  published: { title: "Shared with team", kind: "success" },
  held: { title: "Memory edit saved separately", kind: "info" },
  conflict: { title: "Someone changed it first", kind: "warning" },
  queued: { title: "Queued to share", kind: "queued" },
} satisfies Record<string, ToastInput>;

type ShareReceipt = {
  requestId: string;
  reason?: string;
} & (
  | { status: keyof typeof shareNotices | "approval_required" | "rejected" }
  | {
      status: "review_closed";
      result: {
        request: { status: Exclude<ReviewRequest["status"], "pending"> };
      };
    }
);

export function ShareDialog({
  resource,
  context,
  onClose,
  onCloseAutoFocus,
}: {
  resource: ProjectResource;
  context: ShareDialogContext;
  onClose: () => void;
  onCloseAutoFocus?: (event: Event) => void;
}) {
  const { state } = context;
  const { notify } = useToasts();
  const project = state.projects.find((item) => item.id === resource.projectId);
  const [phase, setPhase] = useState<SharePhase>({ step: "preparing" });
  const [preview, setPreview] = useState<SharePreview | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [acknowledgedPiToken, setAcknowledgedPiToken] = useState<string | null>(
    null,
  );
  const open = useRef(true);
  useEffect(() => {
    open.current = true;
    return () => {
      open.current = false;
    };
  }, []);
  const stale = !context.isCurrent(resource) || !project;
  const accountId = state.user;
  const serviceOrigin = state.config?.apiUrl;
  const { projectId, resourceId } = resource;
  const compactSession =
    context.teamCompactSessions === true && resource.kind === "session";
  const [toolChoice, setToolChoice] = useState<boolean | null>(null);
  const policyRevision = project?.policyRevision;
  useEffect(() => {
    if (!compactSession) return;
    let current = true;
    void invoke<{ includeToolCalls: boolean }>("settings_command", {
      action: "cloud-session-preferences",
      context: { user: accountId, service: serviceOrigin },
    }).then(
      (value) => {
        if (current) setToolChoice(value.includeToolCalls);
      },
      () => {
        if (current) setToolChoice(false);
      },
    );
    return () => {
      current = false;
    };
  }, [accountId, compactSession, serviceOrigin]);

  const previousPolicyRevision = useRef(policyRevision);
  useEffect(() => {
    if (previousPolicyRevision.current === policyRevision) return;
    previousPolicyRevision.current = policyRevision;
    if (phase.step === "preparing" || phase.step === "ready")
      setAttempt((value) => value + 1);
  }, [policyRevision, phase.step]);

  useEffect(() => {
    if (compactSession && toolChoice === null) return;
    let canceled = false;
    setPhase({ step: "preparing" });
    setPreview(null);
    setAcknowledgedPiToken(null);
    void invoke<SharePreview>("resource_command", {
      action: "preview-share",
      input: {
        accountId,
        serviceOrigin,
        projectId,
        resourceId,
        ...(compactSession && {
          compactSession: true,
          includeToolCalls: toolChoice,
        }),
      },
      onProgress: new Channel<SyncProgress>(),
    })
      .then((result) => {
        if (canceled) return;
        productAction()("share_preview_viewed");
        setPreview(result);
        setPhase({ step: "ready" });
      })
      .catch((failure: unknown) => {
        if (!canceled)
          setPhase({ step: "preview-failed", error: String(failure) });
      });
    return () => {
      canceled = true;
    };
  }, [
    attempt,
    accountId,
    serviceOrigin,
    projectId,
    resourceId,
    compactSession,
    toolChoice,
  ]);

  useEffect(() => {
    if (phase.step !== "ready" || !preview?.expiresAt) return;
    const wait = preview.expiresAt * 1000 - Date.now() - 5_000;
    const timer = setTimeout(
      () => setAttempt((value) => value + 1),
      Math.max(0, wait),
    );
    return () => clearTimeout(timer);
  }, [phase.step, preview]);

  const governance = state.governance?.find(
    (entry) => entry.projectId === resource.projectId,
  )?.catalog;
  const baseRevision =
    preview?.baseRevision ??
    resource.sharedRevision ??
    (resource.local ? 0 : resource.revision);
  const classAccess = governance?.access[policyClass(resource)];
  const cachedMode =
    baseRevision > 0
      ? (resource.access?.mode ?? classAccess?.mode)
      : (classAccess?.create ?? resource.access?.create);
  const access =
    preview?.publicationMode ?? (project?.governed ? cachedMode : undefined);
  const files = preview?.files ?? resource.files;
  const bytes =
    preview?.totalBytes ?? files.reduce((total, file) => total + file.size, 0);
  const status = shareStatus({
    phase,
    source: resource.source,
    update: baseRevision > 0,
    stale,
    files: preview?.files?.length,
    access,
    consumer: isConsumer(project),
    online: state.sync?.online !== false,
  });

  const previewIsCompact = preview
    ? preview.compactSession === true
    : compactSession;
  const piSession =
    !previewIsCompact &&
    (resource.source === "pi" || Boolean(preview?.piScope));
  const piConfirmed =
    preview !== null && acknowledgedPiToken === preview.previewToken;

  const openRequest = (review: ReviewRequest["status"]) =>
    context.onOpenRequests(
      projectId,
      review === "pending" ? "open" : "history",
    );

  const submit = async () => {
    if (!preview || stale || (piSession && !piConfirmed)) return;
    const record = productAction();
    record("share_submitted");
    setPhase({ step: "sending", progress: null });
    const onProgress = new Channel<SyncProgress>((progress) => {
      if (open.current) setPhase({ step: "sending", progress });
    });
    try {
      const result = await invoke<ShareReceipt>("resource_command", {
        action: "share",
        input: {
          accountId,
          serviceOrigin,
          projectId,
          resourceId,
          previewToken: preview.previewToken,
          ...(piSession && { acknowledgedPiPreviewToken: acknowledgedPiToken }),
          ...(access === "suggest" && { requireApproval: true }),
        },
        onProgress,
      });
      if (result.status === "published") record(shareEvents[resource.kind]);
      if (result.status === "queued") record("share_queued");
      if (result.status === "conflict") record("share_failed");
      await context.onRefresh().catch(() => {});
      if (
        result.status === "approval_required" ||
        result.status === "rejected" ||
        result.status === "review_closed"
      ) {
        const review =
          result.status === "review_closed"
            ? result.result.request.status
            : result.status === "rejected"
              ? "rejected"
              : "pending";
        if (open.current) setPhase({ step: "approval", review });
        else {
          const { title, kind } = shareReviewOutcomes[review];
          notify({
            title,
            kind,
            action: {
              label: "View request",
              onClick: () => openRequest(review),
            },
          });
        }
        return;
      }
      if (!open.current) {
        if (result.reason === "project_inactive")
          notify({ title: "Queued until project restore", kind: "warning" });
        else if (result.reason === "unsupported")
          notify({ title: "Waiting for Thencee update", kind: "warning" });
        else notify(shareNotices[result.status]);
        return;
      }
      if (result.status === "published" || result.status === "held") {
        notify(shareNotices[result.status]);
        onClose();
      } else if (result.status === "conflict")
        setPhase({ step: "conflict", requestId: result.requestId });
      else if (result.reason === "project_inactive") setPhase({ step: "held" });
      else
        setPhase({
          step: "queued",
          unsupported: result.reason === "unsupported",
        });
    } catch (failure) {
      record("share_failed");
      if (open.current)
        setPhase({ step: "share-failed", error: String(failure) });
      else notify({ title: "Couldn’t share", kind: "error" });
    }
  };

  const reviewConflict = async (requestId: string) => {
    const sharedVersion = (snapshot: Snapshot) => {
      const conflict = snapshot.conflicts.find(
        (item) =>
          item.id === requestId && item.candidate.projectId === projectId,
      );
      return (
        conflict &&
        snapshot.resources.find(
          (item) =>
            item.projectId === projectId &&
            item.resourceId === conflict.resourceId,
        )
      );
    };
    let shared = sharedVersion(state);
    if (!shared) {
      setPhase({ step: "conflict", requestId, checking: true });
      const next = await context.onRefresh().catch(() => undefined);
      if (!open.current) return;
      if (!next) {
        setPhase({
          step: "conflict",
          requestId,
          error: "Couldn’t refresh the project. Try Review changes again.",
        });
        return;
      }
      if (
        next.user !== accountId ||
        next.profile !== state.profile ||
        next.config?.apiUrl !== serviceOrigin
      )
        return;
      shared = sharedVersion(next);
      if (!shared) {
        setPhase({ step: "conflict-unavailable" });
        return;
      }
    }
    onClose();
    context.onOpen(shared, { conflictId: requestId });
  };

  const act = (action: ShareAction) => {
    if (action === "close") onClose();
    else if (action === "retry") setAttempt((value) => value + 1);
    else if (action === "share") void submit();
    else if (action === "requests" && phase.step === "approval") {
      onClose();
      openRequest(phase.review);
    } else if (action === "compare" && phase.step === "conflict") {
      void reviewConflict(phase.requestId);
    }
  };
  const error =
    phase.step === "preview-failed" ||
    phase.step === "share-failed" ||
    phase.step === "conflict"
      ? phase.error && writeError(phase.error)
      : undefined;
  const kindIcon = resourceKindIcons[resource.kind];
  const title = preview?.title ?? resource.title;
  const count = preview?.piScope
    ? `${preview.piScope.entries} saved ${preview.piScope.entries === 1 ? "entry" : "entries"}`
    : `${files.length} ${files.length === 1 ? "file" : "files"}`;
  const detail = `${count} · ${fileSize(bytes)}`;
  const piWarningId = React.useId();
  const compactScopeId = React.useId();
  const projectName = project
    ? `${project.name}${state.config?.mode === "self-hosted" ? " · Self-hosted" : ""}`
    : "";

  return (
    <Modal
      title={status.heading}
      onClose={onClose}
      className="share-dialog"
      onCloseAutoFocus={onCloseAutoFocus}
      error={error}
      footer={
        <>
          {piSession && status.action === "share" && (
            <label className="share-dialog-pi-consent">
              <input
                type="checkbox"
                checked={piConfirmed}
                disabled={!preview || status.actionDisabled || context.busy}
                aria-describedby={piWarningId}
                onChange={(event) =>
                  setAcknowledgedPiToken(
                    event.target.checked && preview
                      ? preview.previewToken
                      : null,
                  )
                }
              />
              Include the complete Pi session
            </label>
          )}
          {status.secondary && (
            <Button size="sm" onClick={() => act(status.secondary!.action)}>
              {status.secondary.label}
            </Button>
          )}
          <Button
            variant="primary"
            size="sm"
            className="share-dialog-action"
            aria-describedby={
              status.action === "share" && preview
                ? piSession
                  ? piWarningId
                  : preview.compactSession
                    ? compactScopeId
                    : undefined
                : undefined
            }
            disabled={
              status.actionDisabled ||
              (status.action === "share" &&
                (context.busy || (piSession && !piConfirmed)))
            }
            onClick={() => act(status.action)}
          >
            {status.actionLabel}
          </Button>
        </>
      }
    >
      <section
        className="share-dialog-preview"
        aria-label="Selected item"
        data-kind={resource.kind}
        data-pi={piSession || undefined}
      >
        <div className="share-dialog-card share-dialog-card--back" />
        <div className="share-dialog-card">
          <span className="share-dialog-kind">
            <Icon icon={kindIcon} size="sm" />
            {kindNames[resource.kind]}
          </span>
          <p className="share-dialog-title" title={title}>
            {title}
          </p>
          <p className="share-dialog-detail" title={detail}>
            {detail}
          </p>
        </div>
        {previewIsCompact &&
          toolChoice !== null &&
          status.action === "share" && (
            <label className="share-dialog-pi-consent">
              <Switch
                checked={toolChoice}
                disabled={context.busy}
                onChange={(event) => {
                  setPreview(null);
                  setToolChoice(event.currentTarget.checked);
                }}
              />
              Include tool calls and results
            </label>
          )}
        {preview?.compactSession && (
          <p className="share-dialog-scope-note" id={compactScopeId}>
            {preview.note}
          </p>
        )}
        {piSession && (
          <p
            className="share-dialog-scope-note"
            id={piWarningId}
            title={preview?.note}
          >
            {preview?.piScope && (
              <span>
                {preview.piScope.offBranchEntries}{" "}
                {preview.piScope.offBranchEntries === 1 ? "entry" : "entries"}{" "}
                outside the current branch.
              </span>
            )}
            Includes any hidden tool records and reasoning.
          </p>
        )}
      </section>
      <dl className="share-dialog-facts">
        <div>
          <dt>
            <Icon icon={FolderIcon} size="sm" />
            Project
          </dt>
          <dd title={projectName}>{projectName}</dd>
        </div>
        <div>
          <dt>
            <Icon icon={UsersIcon} size="sm" />
            People
          </dt>
          <dd>Project members with access</dd>
        </div>
        <div>
          <dt>
            <Icon icon={ActivityIcon} size="sm" />
            Status
          </dt>
          <dd>
            <span
              className={`share-dialog-pill share-dialog-pill--${status.tone}`}
              role="status"
              aria-live="polite"
              title={status.pill}
              data-shimmer={phase.step === "sending" || undefined}
            >
              {status.icon === "loader" ? (
                <ActivityIndicator />
              ) : (
                <Icon icon={statusIcons[status.icon]} size="sm" />
              )}
              <span>{status.pill}</span>
            </span>
          </dd>
        </div>
      </dl>
    </Modal>
  );
}
