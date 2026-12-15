import { useEffect, useId, useState } from "react";
import { productAction } from "../platform/desktop-usage.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import { Switch } from "../ui/switch.js";
import { SourceFolders, useSourceFolders } from "./source-folders.js";
import type { RepositoryController } from "./use-repositories.js";

export function RepositoryFolders({
  projectId,
  onClose,
  refresh,
  call,
}: {
  projectId: string;
  onClose: () => void;
  refresh: () => Promise<unknown>;
  call: RepositoryController["call"];
}) {
  const selection = useSourceFolders();
  const [results, setResults] = useState<Record<string, { error?: string }>>(
    {},
  );
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [rememberGitHub, setRememberGitHub] = useState(false);
  const [separateOnUnavailable, setSeparateOnUnavailable] = useState(false);
  const linkHintId = useId();
  const separateHintId = useId();
  const [reviewRound, setReviewRound] = useState(0);
  const [review, setReview] = useState<{
    scope: string;
    notes: Record<string, string>;
    blocked: ReadonlySet<string>;
  }>();
  const reviewPaths = JSON.stringify(selection.folders);
  const reviewScope = `${projectId}:${reviewRound}:${reviewPaths}`;
  const checking = reviewPaths !== "[]" && review?.scope !== reviewScope;
  const pending = selection.folders.filter(
    (path) =>
      !review?.blocked.has(path) && (!results[path] || results[path].error),
  );

  useEffect(() => {
    if (reviewPaths === "[]") return;
    let canceled = false;
    void call<
      {
        path: string;
        state: "matches" | "new" | "verify" | "blocked";
        source?: { name: string };
        message?: string;
      }[]
    >("review-source-folders", { projectId, paths: JSON.parse(reviewPaths) })
      .then((rows) => {
        if (canceled) return;
        setReview({
          scope: reviewScope,
          blocked: new Set(
            rows
              .filter((row) => row.state === "blocked")
              .map((row) => row.path),
          ),
          notes: Object.fromEntries(
            rows.map((row) => [
              row.path,
              row.state === "matches" && row.source
                ? `Matches ${row.source.name}`
                : row.state === "new"
                  ? "New source"
                  : (row.message ?? "Needs checking"),
            ]),
          ),
        });
      })
      .catch(() => {
        if (canceled) return;
        setReview((previous) => ({
          scope: reviewScope,
          notes: Object.fromEntries(
            Object.entries(previous?.notes ?? {}).filter(([path]) =>
              previous?.blocked.has(path),
            ),
          ),
          blocked: previous?.blocked ?? new Set(),
        }));
      });
    return () => {
      canceled = true;
    };
  }, [call, projectId, reviewPaths, reviewScope]);

  async function run(action: () => Promise<unknown>) {
    setError("");
    setBusy(true);
    try {
      await action();
    } catch (error) {
      setError(String(error));
    } finally {
      setBusy(false);
    }
  }

  async function connect() {
    const record = productAction();
    const next = { ...results };
    let connected = false;
    for (const path of pending) {
      try {
        if (
          await call<boolean>("connect-source-folder", {
            projectId,
            path,
            ...(rememberGitHub && { rememberGitHub: true }),
            ...(separateOnUnavailable &&
              results[path]?.error && {
                separateOnUnavailable: true,
              }),
          })
        ) {
          connected = true;
        }
        next[path] = {};
      } catch (error) {
        next[path] = {
          error: error instanceof Error ? error.message : String(error),
        };
      }
      setResults({ ...next });
    }
    if (connected) record("source_connected");
    try {
      await refresh();
    } finally {
      setReviewRound((round) => round + 1);
    }
  }

  return (
    <Modal
      title="Connect local folders"
      className="repository-dialog repository-folders-dialog"
      closeDisabled={busy}
      onClose={() => {
        if (!busy) onClose();
      }}
      error={error}
      fullWidthError
      footer={
        <>
          <Button size="sm" disabled={busy} onClick={onClose}>
            Done
          </Button>
          <Button
            size="sm"
            variant="primary"
            disabled={busy || checking || pending.length === 0}
            onClick={() => void run(connect)}
          >
            {busy && <ActivityIndicator />}
            Connect folders
          </Button>
        </>
      }
    >
      <SourceFolders
        selection={selection}
        busy={busy}
        folderNotes={review?.scope === reviewScope ? review.notes : undefined}
        folderResults={results}
        blockedFolders={review?.blocked}
        run={(action) => void run(action)}
      />
      {pending.length > 0 && (
        <div className="repository-folder-options">
          <div className="repository-folder-option">
            <div>
              <label htmlFor={`${linkHintId}-switch`}>
                Link GitHub repositories
              </label>
              <p id={linkHintId}>Shares repository names with the project.</p>
            </div>
            <Switch
              id={`${linkHintId}-switch`}
              checked={rememberGitHub}
              disabled={busy}
              onChange={(event) => setRememberGitHub(event.target.checked)}
              aria-describedby={linkHintId}
            />
          </div>
          {!busy &&
            !checking &&
            pending.some((path) => results[path]?.error) && (
              <div className="repository-folder-option">
                <div>
                  <label htmlFor={`${separateHintId}-switch`}>
                    Allow separate sources
                  </label>
                  <p id={separateHintId}>For different repositories only.</p>
                </div>
                <Switch
                  id={`${separateHintId}-switch`}
                  checked={separateOnUnavailable}
                  disabled={busy}
                  onChange={(event) =>
                    setSeparateOnUnavailable(event.target.checked)
                  }
                  aria-describedby={separateHintId}
                />
              </div>
            )}
        </div>
      )}
    </Modal>
  );
}
