import { useProductView } from "../platform/desktop-usage.js";
import { invoke } from "../platform/product-command.js";
import { useEffect, useRef, useState } from "react";
import { Button } from "../ui/button.js";
import { ResourceContent } from "../reader/resource-content.js";
import { Modal } from "../ui/modal.js";
import { FileReview } from "../reader/file-review.js";
import type { FileManifestEntry } from "../reader/diff-model.js";
import { consumerNotice } from "../access/knowledge-roles.js";
import { handleReviewTab } from "./review-focus.js";

interface UploadPreview {
  kind?: "memory" | "plan";
  previewToken: string;
  title: string;
  revision: number;
  before: Record<string, string>;
  files: Record<string, string>;
  beforeManifest: FileManifestEntry[];
  afterManifest: FileManifestEntry[];
  note: string;
}

export function QueuedUploadReview({
  input,
  title,
  stale,
  consumer,
  parentBusy,
  onClose,
  onRefresh,
  onNotice,
}: {
  input: {
    accountId: string | null;
    serviceOrigin?: string;
    projectId: string;
    resourceId: string;
    uploadId: string;
  };
  title: string;
  stale: boolean;
  consumer: boolean;
  parentBusy: boolean;
  onClose: () => void;
  onRefresh: () => Promise<unknown>;
  onNotice: (message: string) => void;
}) {
  const [preview, setPreview] = useState<UploadPreview | null>(null);
  const [error, setError] = useState("");
  const [loading, setLoading] = useState(true);
  const [busy, setBusy] = useState(false);
  const [attempt, setAttempt] = useState(0);
  const mounted = useRef(true);
  const submitting = useRef(false);
  const dismiss = useRef<HTMLButtonElement>(null);
  const current = useRef(!stale);
  current.current = !stale;
  const { accountId, serviceOrigin, projectId, resourceId, uploadId } = input;
  useEffect(() => {
    mounted.current = true;
    return () => {
      mounted.current = false;
    };
  }, []);
  useEffect(() => {
    let cancelled = false;
    setLoading(true);
    setError("");
    setPreview(null);
    void invoke<UploadPreview>("resource_command", {
      action: "preview-upload",
      input: { accountId, serviceOrigin, projectId, resourceId, uploadId },
    })
      .then((result) => {
        if (!cancelled && current.current) setPreview(result);
      })
      .catch((failure: unknown) => {
        if (!cancelled) setError(String(failure));
      })
      .finally(() => {
        if (!cancelled) setLoading(false);
      });
    return () => {
      cancelled = true;
    };
  }, [attempt, accountId, serviceOrigin, projectId, resourceId, uploadId]);
  useProductView(preview ? "upload_review_viewed" : undefined, resourceId);
  const submit = async (keep = false) => {
    if (submitting.current || !preview || stale || parentBusy) return;
    submitting.current = true;
    setBusy(true);
    setError("");
    try {
      await invoke("resource_command", {
        action: keep ? "keep-upload-local" : "retry-upload",
        input: { ...input, previewToken: preview.previewToken },
      });
      if (!mounted.current || !current.current) return;
      onNotice(
        keep
          ? "Memory snapshot saved as a private draft"
          : preview.kind === "memory"
            ? "Reviewed memory upload queued"
            : "Reviewed plan update queued",
      );
      await onRefresh();
      if (mounted.current) onClose();
    } catch (failure: unknown) {
      if (mounted.current) {
        setError(String(failure));
        if (preview.kind !== "memory") setPreview(null);
      }
    } finally {
      submitting.current = false;
      if (mounted.current) setBusy(false);
    }
  };
  const retryable = !loading && !preview && !stale;
  const keepable = preview?.kind === "memory";
  const besideAnAction = retryable || keepable || !consumer;
  const reloadWithFocusOnDismiss = () => {
    dismiss.current?.focus();
    setAttempt((value) => value + 1);
  };
  return (
    <Modal
      title="Review queued upload"
      className="changes-review-modal"
      onClose={() => {
        if (!busy) onClose();
      }}
      onEscapeKeyDown={(event) => {
        if (busy) event.preventDefault();
      }}
      onKeyDownCapture={handleReviewTab}
      onCloseAutoFocus={(event) => {
        event.preventDefault();
        const resource = document.querySelector<HTMLElement>(
          `button[data-resource-id="${CSS.escape(resourceId)}"]`,
        );
        (
          resource ??
          document.querySelector<HTMLElement>(".workspace-header .sync-status")
        )?.focus();
      }}
      size="wide"
      closeLabel="Close queued upload review"
      closeDisabled={busy}
      footer={
        <>
          {retryable && (
            <Button
              size="sm"
              disabled={busy || parentBusy}
              onClick={reloadWithFocusOnDismiss}
            >
              Review latest version
            </Button>
          )}
          <Button
            ref={dismiss}
            size="sm"
            variant={besideAnAction ? "tertiary" : "secondary"}
            disabled={busy}
            onClick={onClose}
          >
            {besideAnAction ? "Cancel" : "Close"}
          </Button>
          {keepable && (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy || parentBusy || stale}
              onClick={() => void submit(true)}
            >
              Keep as private draft
            </Button>
          )}
          {!consumer && (
            <Button
              size="sm"
              disabled={busy || parentBusy || loading || !preview || stale}
              aria-busy={busy}
              onClick={() => void submit()}
            >
              {busy
                ? "Queuing update…"
                : preview?.kind === "memory"
                  ? "Retry after upgrade"
                  : "Queue reviewed update"}
            </Button>
          )}
        </>
      }
    >
      <div className="changes-review-body">
        {consumer && <p>{consumerNotice}</p>}
        {preview?.kind !== "memory" && (
          <div className="review-versions" aria-label="Compared versions">
            <span className="version-pill">
              {preview
                ? `Shared version ${preview.revision}`
                : "Shared version"}
            </span>
            <span aria-hidden="true">to</span>
            <span className="sr-only">compared with</span>
            <span className="version-pill">Queued snapshot</span>
          </div>
        )}
        <h3>{preview?.title ?? title}</h3>
        {stale ? (
          <p role="alert">
            This item or account changed. Close this review and open the upload
            again.
          </p>
        ) : (
          <>
            {error && <p role="alert">{error}</p>}
            {loading && <p role="status">Loading the upload review…</p>}
            {preview && (
              <>
                <p>{preview.note}</p>
                {preview.kind === "memory" ? (
                  Object.entries(preview.files).map(([path, content]) => (
                    <ResourceContent
                      key={path}
                      inspection={{ content, previous: null, paths: null }}
                      changes={false}
                      markdown={false}
                    />
                  ))
                ) : (
                  <FileReview
                    before={preview.before}
                    files={preview.files}
                    beforeManifest={preview.beforeManifest}
                    afterManifest={preview.afterManifest}
                  />
                )}
              </>
            )}
          </>
        )}
      </div>
    </Modal>
  );
}
