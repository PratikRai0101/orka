import { productAction, useProductView } from "../platform/desktop-usage.js";
import {
  EyeIcon,
  FolderIcon,
  MessageSquareIcon,
  PencilIcon,
  XIcon,
} from "lucide-react";
import { type IconGlyph } from "../ui/icons.js";
import React, {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { invoke } from "../platform/product-command.js";
import type { AccessMode } from "@portable/protocol";
import type {
  Inspection,
  LocalDraft,
  Project,
  ProjectResource,
  Snapshot,
} from "../../types.js";
import { Drawer } from "../ui/modal.js";
import { handleReviewTab } from "../sharing/review-focus.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { IconButton } from "../ui/icon-button.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { FileDiffCard } from "../reader/file-diff.js";
import { homeRelativePath, sourcePath } from "../projects/project-sources.js";
import { ReaderState } from "./skill-state.js";
import {
  changedFiles,
  type FileChange,
  type FileManifestEntry,
} from "../reader/diff-model.js";
import {
  accessNames,
  governanceCall,
  type InstallPreview,
} from "../access/project-permissions.js";
import { consumerNotice, isConsumer } from "../access/knowledge-roles.js";
import { writeError } from "../sync/sync-issues.js";
import {
  actionableDraftStatuses,
  skillAccessMode,
  skillBinding,
  skillDraft,
} from "./skill-review-state.js";

export type ReviewMode = "outgoing" | "incoming";

interface Loaded {
  changes: (FileChange & { copyPath?: string })[];
  revision: number;
  token?: string;
  dirty: boolean;
  localCopies?: { paths: string[]; allPresent: boolean; differ: boolean };
  draft?: LocalDraft;
  signature: string;
}

type Phase =
  { status: "loading" } | { status: "error" } | ({ status: "ready" } & Loaded);

const sampleLoaded: Loaded = {
  changes: [
    {
      path: "SKILL.md",
      status: "modified",
      before:
        "# Review checklist\n\nRead the issue report.\nInspect related pull requests.\n",
      after:
        "# Review checklist\n\nRead the issue report and confirm the root cause.\nInspect related pull requests.\n",
    },
  ],
  revision: 1,
  dirty: false,
  signature: "",
};

const accessIcons: Record<AccessMode, IconGlyph> = {
  publish: PencilIcon,
  suggest: MessageSquareIcon,
  read: EyeIcon,
  hidden: EyeIcon,
};

const stalePattern = /review the update again/i;

export interface SkillReviewOverlayProps {
  mode: ReviewMode;
  project: Project;
  resource: ProjectResource;
  state: Snapshot;
  onClose: () => void;
  onRefresh: () => Promise<void>;
  onNotice: (message: string) => void;
  onCloseAutoFocus?: (event: Event) => void;
}

export function SkillReviewOverlay({
  mode,
  project,
  resource,
  state,
  onClose,
  onRefresh,
  onNotice,
  onCloseAutoFocus,
}: SkillReviewOverlayProps) {
  const removal = mode === "incoming" && resource.deleted;
  const title =
    mode === "outgoing"
      ? "Review local edits"
      : removal
        ? "Review skill removal"
        : "Review local update";
  const binding = skillBinding(state, resource);
  const folder = sourcePath(project, resource.sourceId);
  const outgoingDraft =
    mode === "outgoing" ? skillDraft(state, resource) : undefined;
  const signature = JSON.stringify([
    resource.revision,
    resource.hash,
    binding,
    outgoingDraft?.id,
    outgoingDraft?.status,
    outgoingDraft?.resource.files,
  ]);
  const access = skillAccessMode(resource, state, project);
  const [phase, setPhase] = useState<Phase>({ status: "loading" });
  type ReviewAction = "install" | "keep" | "submit" | "refresh";
  const [activeAction, setActiveAction] = useState<ReviewAction | null>(null);
  const busy = activeAction !== null;
  const [stale, setStale] = useState(false);
  const [failure, setFailure] = useState("");
  const generation = useRef(0);
  const latest = useRef({ state, resource, signature });
  useLayoutEffect(() => {
    latest.current = { state, resource, signature };
  }, [state, resource, signature]);
  const call = useCallback(
    <T,>(action: string, input: Record<string, unknown> = {}) =>
      governanceCall<T>(action, { projectId: project.id, ...input }),
    [project.id],
  );
  const load = useCallback(async () => {
    const current = ++generation.current;
    const {
      state: currentState,
      resource: currentResource,
      signature: currentSignature,
    } = latest.current;
    setPhase({ status: "loading" });
    setStale(false);
    setFailure("");
    try {
      let loaded: Loaded;
      if (mode === "incoming") {
        const preview = await call<InstallPreview>("preview-install", {
          resourceId: currentResource.resourceId,
        });
        const copies = preview.copies?.length
          ? preview.copies
          : [
              {
                path: "",
                files: preview.before,
                manifest: preview.beforeManifest,
              },
            ];
        const present = copies.filter((copy) =>
          copy.manifest
            ? copy.manifest.length > 0
            : Object.keys(copy.files).length > 0,
        );
        const [first, ...others] = present;
        const paths = preview.copies?.length
          ? preview.copies.map((copy) => copy.path)
          : (skillBinding(currentState, currentResource)?.paths ?? []);
        loaded = {
          localCopies: {
            paths,
            allPresent:
              Boolean(preview.copies?.length) &&
              present.length === paths.length,
            differ: others.some((copy) =>
              changedFiles(first.files, copy.files, {
                beforeManifest: first.manifest,
                afterManifest: copy.manifest,
              }).some((change) => !change.comparisonUnavailable),
            ),
          },
          changes: copies.flatMap((copy) =>
            changedFiles(copy.files, removal ? {} : preview.after, {
              beforeManifest: copy.manifest,
              afterManifest: removal ? [] : preview.afterManifest,
            }).map((change) => ({
              ...change,
              copyPath: copies.length > 1 ? copy.path : undefined,
            })),
          ),
          revision: preview.revision,
          token: preview.token,
          dirty: preview.dirty,
          signature: currentSignature,
        };
      } else {
        const draft = skillDraft(currentState, currentResource);
        if (!draft)
          loaded = {
            changes: [],
            revision: currentResource.revision,
            dirty: false,
            signature: currentSignature,
          };
        else {
          const detail = await call<{
            files: Record<string, string>;
            draft?: LocalDraft;
            manifest?: FileManifestEntry[];
          }>("draft", { id: draft.id });
          const shared: Record<string, string> = {};
          const sharedManifest = await Promise.all(
            currentResource.files.map(async (file) => {
              const inspection = await invoke<Inspection>("inspect_resource", {
                id: currentResource.resourceId,
                file: file.path,
                conflictId: null,
              });
              if (inspection.content !== null)
                shared[file.path] = inspection.content;
              return { ...file, binary: inspection.content === null };
            }),
          );
          loaded = {
            changes: changedFiles(shared, detail.files, {
              beforeManifest: sharedManifest,
              afterManifest:
                detail.manifest ??
                detail.draft?.resource.files ??
                draft.resource.files,
            }),
            revision: currentResource.revision,
            dirty: false,
            draft: detail.draft ?? draft,
            signature: currentSignature,
          };
        }
      }
      if (current === generation.current)
        setPhase({ status: "ready", ...loaded });
    } catch {
      if (current === generation.current) setPhase({ status: "error" });
    }
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [call, mode, removal, resource.resourceId, resource.revision]);
  useEffect(() => {
    void load();
  }, [load]);
  useEffect(() => {
    if (phase.status === "ready" && phase.signature !== signature)
      setStale(true);
  }, [phase, signature]);

  const run = async (
    kind: ReviewAction,
    action: () => Promise<void>,
    onError: (message: string) => void,
  ) => {
    if (busy) return;
    setActiveAction(kind);
    setFailure("");
    try {
      await action();
    } catch (error) {
      onError(String(error));
    } finally {
      setActiveAction(null);
    }
  };
  useProductView(
    mode === "incoming" && phase.status === "ready"
      ? "skill_install_reviewed"
      : undefined,
  );
  const finishIncoming = (action: "install" | "keep") =>
    run(
      action,
      async () => {
        if (phase.status !== "ready" || !phase.token) return;
        if (phase.signature !== latest.current.signature) {
          setStale(true);
          return;
        }
        const keep = action === "keep";
        const record = productAction();
        await call(keep ? "keep-skill-copies" : "apply-install", {
          resourceId: resource.resourceId,
          token: phase.token,
          ...(keep ? {} : { preserveLocal: true }),
        });
        if (!keep)
          record(removal ? "skill_removal_applied" : "skill_installed");
        onNotice(
          keep
            ? "Local skill copies kept"
            : removal
              ? "Reviewed version removed"
              : "Reviewed version installed",
        );
        await onRefresh();
        onClose();
      },
      (message) => {
        if (action === "install") productAction()("skill_install_failed");
        if (stalePattern.test(message)) setStale(true);
        else setFailure(message);
      },
    );
  const submit = () =>
    run(
      "submit",
      async () => {
        if (phase.status !== "ready" || !phase.draft) return;
        if (stale || phase.signature !== latest.current.signature) {
          setStale(true);
          return;
        }
        await call("submit-draft", {
          id: phase.draft.id,
          reviewedFiles: phase.draft.resource.files,
          reviewedRevision: phase.revision,
          ...(access === "publish" ? { publishIfAllowed: true } : {}),
        });
        onNotice(
          access === "publish"
            ? "Update queued for publishing."
            : "Suggestion submitted for publisher review.",
        );
        await onRefresh();
        onClose();
      },
      (message) => {
        if (stalePattern.test(message)) setStale(true);
        else if (writeError(message) === consumerNotice)
          setFailure(consumerNotice);
        else
          setFailure(
            access === "publish"
              ? "Couldn’t queue update"
              : "Couldn’t send suggestion",
          );
      },
    );
  const refreshDraft = () =>
    run(
      "refresh",
      async () => {
        if (phase.status !== "ready") return;
        const draft = skillDraft(latest.current.state, latest.current.resource);
        if (draft && actionableDraftStatuses.includes(draft.status))
          await call("refresh-draft", { id: draft.id });
        await onRefresh();
        await load();
      },
      (message) => setFailure(message),
    );

  const bodyRef = useRef<HTMLDivElement>(null);
  const [hasMore, setHasMore] = useState(false);
  const measure = useCallback(() => {
    const body = bodyRef.current;
    if (!body) return;
    setHasMore(body.scrollTop + body.clientHeight < body.scrollHeight - 1);
  }, []);
  useLayoutEffect(() => {
    measure();
    const body = bodyRef.current;
    if (!body || typeof ResizeObserver === "undefined") return;
    const observer = new ResizeObserver(measure);
    observer.observe(body);
    for (const child of Array.from(body.children)) observer.observe(child);
    return () => observer.disconnect();
  }, [measure, phase]);

  const ready = phase.status === "ready" ? phase : null;
  const copies = ready?.localCopies;
  const copiesLabel = copies?.allPresent
    ? "Affected copies"
    : "Affected locations";
  const otherCopies = copies?.allPresent ? copies.paths.length - 1 : 0;
  const draftActionable = Boolean(
    ready?.draft && actionableDraftStatuses.includes(ready.draft.status),
  );
  const draftNeedsRefresh = Boolean(
    ready?.draft && ["stale", "rejected"].includes(ready.draft.status),
  );
  const versionLabel = `Version ${ready?.revision ?? resource.revision}`;
  const empty = phase.status === "error" || ready?.changes.length === 0;
  const preservationDescriptionId = useId();
  const refusedAsConsumer = failure === consumerNotice;
  const consumer = isConsumer(project) || refusedAsConsumer;
  const consumerNoteId = useId();
  const consumerClose = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (refusedAsConsumer) consumerClose.current?.focus();
  }, [refusedAsConsumer]);
  const footer = (() => {
    if (!ready) return null;
    const outgoing = mode === "outgoing";
    if (outgoing && consumer)
      return (
        <>
          <p id={consumerNoteId} className="review-footer-note" role="status">
            {consumerNotice}
          </p>
          <Button
            ref={consumerClose}
            size="sm"
            aria-describedby={consumerNoteId}
            onClick={onClose}
          >
            Close
          </Button>
        </>
      );
    if (outgoing && (!ready.draft || access === "read" || access === "hidden"))
      return null;
    if (stale)
      return (
        <Button
          size="sm"
          variant="primary"
          disabled={busy}
          onClick={() => void (outgoing ? refreshDraft() : load())}
        >
          Review latest
        </Button>
      );
    if (ready.changes.length === 0) return null;
    if (outgoing) {
      if (draftNeedsRefresh)
        return (
          <Button size="sm" disabled={busy} onClick={() => void refreshDraft()}>
            Review latest and retry
          </Button>
        );
      if (!draftActionable) return null;
    }
    const label = outgoing
      ? access === "publish"
        ? "Publish update"
        : "Send for approval"
      : removal
        ? ready.dirty
          ? "Keep edits and remove"
          : "Remove from this Mac"
        : ready.dirty
          ? "Keep edits and install"
          : "Install update";
    const keeping = activeAction === "keep";
    const busyLabel = keeping
      ? "Keeping local copies"
      : outgoing
        ? access === "publish"
          ? "Publishing update"
          : "Sending suggestion"
        : removal
          ? "Removing"
          : "Installing";
    const preserveEdits = !outgoing && ready.dirty;
    const canKeep = preserveEdits && !removal && Boolean(ready.token);
    return (
      <>
        {busy && !outgoing ? (
          <p className="review-footer-status" role="status">
            {busyLabel}…
          </p>
        ) : (
          failure && <p className="review-footer-note">{failure}</p>
        )}
        {canKeep && (
          <Button
            size="sm"
            variant="secondary"
            disabled={busy}
            aria-busy={keeping || undefined}
            onClick={() => void finishIncoming("keep")}
          >
            Keep local copies
          </Button>
        )}
        <Button
          size="sm"
          variant="primary"
          className="review-action"
          disabled={busy}
          aria-busy={(busy && !keeping) || undefined}
          aria-label={busy && !keeping ? busyLabel : undefined}
          aria-describedby={
            preserveEdits ? preservationDescriptionId : undefined
          }
          onClick={() => void (outgoing ? submit() : finishIncoming("install"))}
        >
          {busy && !keeping ? (
            <>
              <span className="review-action-label" aria-hidden="true">
                {outgoing ? label : `${busyLabel}…`}
              </span>
              <span
                className="activity-indicator review-action-spinner"
                aria-hidden="true"
              />
            </>
          ) : failure && !canKeep ? (
            "Try again"
          ) : (
            label
          )}
        </Button>
        {preserveEdits && (
          <span className="sr-only" id={preservationDescriptionId}>
            Your local edits will be saved privately on this Mac before
            {removal ? " removal." : " installation."}
          </span>
        )}
      </>
    );
  })();

  return (
    <Drawer
      title={title}
      className={`review-drawer${empty ? " review-drawer--empty" : ""}`}
      onClose={() => {
        if (!busy) onClose();
      }}
      onEscapeKeyDown={(event) => {
        if (busy) event.preventDefault();
      }}
      onCloseAutoFocus={onCloseAutoFocus}
      onKeyDownCapture={handleReviewTab}
    >
      <header className="review-header">
        <div className="review-heading">
          <h2>{title}</h2>
          {!empty && (
            <div className="review-versions" aria-label="Compared versions">
              {mode === "outgoing" ? (
                <>
                  <span className="version-pill">{versionLabel}</span>
                  <span aria-hidden="true">to</span>
                  <span className="sr-only">compared with</span>
                  <span className="version-pill">This Mac</span>
                </>
              ) : removal ? (
                <span className="version-pill">This Mac</span>
              ) : (
                <>
                  <span className="version-pill">This Mac</span>
                  <span aria-hidden="true">to</span>
                  <span className="sr-only">compared with</span>
                  <span className="version-pill">{versionLabel}</span>
                </>
              )}
            </div>
          )}
        </div>
        <IconButton
          icon={XIcon}
          size="sm"
          variant="tertiary"
          aria-label="Close review"
          disabled={busy}
          onClick={onClose}
        />
      </header>
      <div className="review-scroll">
        <div className="review-body" ref={bodyRef} onScroll={measure}>
          {copies && copies.paths.length > 0 && (
            <section className="review-copies" aria-label={copiesLabel}>
              <p className="review-note">
                {copies.differ ? "Copies don’t match" : copiesLabel}
                {" · "}
                {copies.paths.length}{" "}
                {copies.allPresent
                  ? copies.paths.length === 1
                    ? "copy"
                    : "copies"
                  : copies.paths.length === 1
                    ? "location"
                    : "locations"}
              </p>
              <ul>
                {copies.paths.map((path) => (
                  <li key={path}>
                    <Icon icon={FolderIcon} size="sm" />
                    <span title={path}>
                      {folder && path.startsWith(`${folder}/`)
                        ? path.slice(folder.length + 1)
                        : homeRelativePath(path)}
                    </span>
                  </li>
                ))}
              </ul>
            </section>
          )}
          {phase.status === "error" ? (
            <ReaderState
              size="overlay"
              tone="alert"
              illustration="preview-unavailable"
              title="Preview unavailable"
              action={
                <Button
                  size="sm"
                  variant="tertiary"
                  onClick={() => void load()}
                >
                  Retry
                </Button>
              }
            />
          ) : (
            <LoadingRegion
              id="skill-review"
              label="Loading changes…"
              data={ready}
              sample={sampleLoaded}
            >
              {(loaded) =>
                loaded.changes.length === 0 ? (
                  mode === "outgoing" ? (
                    <ReaderState
                      size="overlay"
                      illustration="up-to-date"
                      title="No local edits"
                      message="This Mac matches the shared version."
                    />
                  ) : (
                    <ReaderState
                      size="overlay"
                      illustration="up-to-date"
                      title="Up to date"
                      message="This Mac has the approved version."
                    />
                  )
                ) : (
                  <div className="review-files">
                    {mode === "outgoing" && (
                      <span className={`access-pill access-pill--${access}`}>
                        <Icon icon={accessIcons[access]} size="sm" />
                        <span className="sr-only">Skill access: </span>
                        {accessNames[access]}
                      </span>
                    )}
                    {stale && (
                      <p
                        className="detail-status detail-status--warning"
                        role="status"
                      >
                        Files changed since this preview.
                      </p>
                    )}
                    {otherCopies > 0 && (
                      <p className="review-note">
                        {removal
                          ? "Removing this skill also affects "
                          : "Installing the shared version also updates "}
                        {otherCopies === 1
                          ? "one other local copy"
                          : `${otherCopies} other local copies`}
                        {" on this Mac."}
                      </p>
                    )}
                    {loaded.changes.map((change, index) => (
                      <React.Fragment
                        key={JSON.stringify([change.copyPath, change.path])}
                      >
                        {change.copyPath &&
                          change.copyPath !==
                            loaded.changes[index - 1]?.copyPath && (
                            <p className="review-note">
                              Local copy: {change.copyPath}
                            </p>
                          )}
                        <FileDiffCard
                          path={change.path}
                          before={change.before}
                          after={change.after}
                          status={change.status}
                          binary={change.binary}
                          comparisonUnavailable={change.comparisonUnavailable}
                          executableChange={change.executableChange}
                        />
                      </React.Fragment>
                    ))}
                  </div>
                )
              }
            </LoadingRegion>
          )}
        </div>
        <div
          className="review-fade"
          data-visible={hasMore}
          aria-hidden="true"
        />
      </div>
      {footer && <footer className="review-footer">{footer}</footer>}
    </Drawer>
  );
}
