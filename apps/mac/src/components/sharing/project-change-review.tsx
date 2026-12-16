import React, { useEffect, useId, useRef } from "react";
import type { Resource } from "@portable/protocol";
import type { LocalDraft } from "../../types.js";
import { consumerNotice } from "../access/knowledge-roles.js";
import { Button } from "../ui/button.js";
import { FileReview } from "../reader/file-review.js";
import { Modal } from "../ui/modal.js";
import { displayText } from "../library/resource-presentation.js";
import { handleReviewTab } from "./review-focus.js";
import type { FileManifestEntry } from "../reader/diff-model.js";

export interface SuggestionDetail {
  draft: LocalDraft;
  files: Record<string, string>;
  related: { resource: Resource; duplicate: boolean }[];
  canPublish?: boolean;
  baseRevision?: number;
  before?: Record<string, string>;
  manifest?: FileManifestEntry[];
  beforeManifest?: FileManifestEntry[];
  sourceUnavailable?: boolean;
}

export function ProjectChangeReview({
  detail,
  consumer,
  busy,
  error,
  onClose,
  onRefresh,
  onSubmit,
}: {
  detail: SuggestionDetail;
  consumer: boolean;
  busy: boolean;
  error: string;
  onClose: () => void;
  onRefresh: () => Promise<void>;
  onSubmit: () => Promise<void>;
}) {
  const { draft } = detail;
  const resource = draft.resource;
  const refusedAsConsumer = error === consumerNotice;
  const readOnly = consumer || refusedAsConsumer;
  const canSubmit = draft.status === "local" && !detail.sourceUnavailable;
  const showReviewNote = canSubmit && !detail.canPublish;
  const reviewNoteId = useId();
  const close = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    if (refusedAsConsumer) close.current?.focus();
  }, [refusedAsConsumer]);
  const sharedVersion = detail.baseRevision
    ? `Version ${detail.baseRevision}`
    : Object.keys(detail.before ?? {}).length > 0
      ? "Shared version"
      : "Not shared";
  return (
    <Modal
      title="Review changes"
      className="changes-review-modal"
      onClose={() => {
        if (!busy) onClose();
      }}
      onEscapeKeyDown={(event) => {
        if (busy) event.preventDefault();
      }}
      onKeyDownCapture={handleReviewTab}
      size="wide"
      closeLabel="Close review changes"
      closeDisabled={busy}
      footer={
        readOnly ? (
          <Button ref={close} size="sm" disabled={busy} onClick={onClose}>
            Close
          </Button>
        ) : (
          <>
            {showReviewNote && (
              <p id={reviewNoteId} className="review-footer-note">
                A publisher must approve this update before it’s shared.
              </p>
            )}
            {["stale", "rejected"].includes(draft.status) && (
              <Button
                size="sm"
                disabled={busy}
                onClick={() => void onRefresh()}
              >
                Review latest and retry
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
              variant="primary"
              disabled={busy || !canSubmit}
              aria-busy={busy}
              aria-describedby={showReviewNote ? reviewNoteId : undefined}
              onClick={() => void onSubmit()}
            >
              {detail.canPublish ? "Publish update" : "Request review"}
            </Button>
          </>
        )
      }
    >
      <div className="changes-review-body">
        {consumer && <p>{consumerNotice}</p>}
        <div className="review-versions" aria-label="Compared versions">
          <span className="version-pill">{sharedVersion}</span>
          <span aria-hidden="true">to</span>
          <span className="sr-only">compared with</span>
          <span className="version-pill">This Mac</span>
        </div>
        <h3>{displayText(resource.title)}</h3>
        <p>
          Scope: {resource.memory?.scope || "Project"} · Provider:{" "}
          {resource.memory?.provider ?? resource.source}
        </p>
        <p>
          Known source context: {resource.contextSources?.length ?? 0}{" "}
          resources. Sharing keeps their audience restrictions.
        </p>
        {(resource.memory?.supersedes?.length ?? 0) > 0 && (
          <p>Supersedes: {resource.memory!.supersedes.join(", ")}</p>
        )}
        {error && <p role="alert">{error}</p>}
        {detail.sourceUnavailable && (
          <p role="status">
            This source is no longer available in this project. The saved
            changes remain private on this Mac.
          </p>
        )}
        <FileReview
          files={resource.deleted ? {} : detail.files}
          before={detail.before}
          beforeManifest={detail.beforeManifest}
          afterManifest={
            resource.deleted ? [] : (detail.manifest ?? draft.resource.files)
          }
        />
        {detail.related?.length > 0 && (
          <section>
            <h3>Related shared knowledge</h3>
            {detail.related.map((related) => (
              <p key={related.resource.resourceId}>
                {displayText(related.resource.title)}
                {related.duplicate
                  ? " · Same content"
                  : " · Review scope and possible conflicts"}
              </p>
            ))}
          </section>
        )}
      </div>
    </Modal>
  );
}
