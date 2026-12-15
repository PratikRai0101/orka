import { useEffect, useRef, useState } from "react";
import type { ProjectResource } from "../../types.js";
import { isShared } from "../library/index-pages.js";
import { invoke } from "../platform/product-command.js";
import { readsToolCalls, sourceName } from "../projects/source-label.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import { Switch } from "../ui/switch.js";
import { useToasts } from "../ui/toasts.js";
import { fileSize } from "./share-dialog.js";

interface PrivatePreview {
  title: string;
  snapshotHash: string;
  expectedRevision: number;
  saved: boolean;
  bytes: number;
  files: string[];
}

export function PrivateCloudDialog({
  resource,
  accountId,
  serviceOrigin,
  stale,
  savingOff,
  onRefresh,
  onClose,
  onCloseAutoFocus,
}: {
  resource: ProjectResource;
  accountId: string | null | undefined;
  serviceOrigin: string | undefined;
  stale: boolean;
  savingOff: boolean;
  onRefresh: () => void;
  onClose: () => void;
  onCloseAutoFocus: (event: Event) => void;
}) {
  const { notify } = useToasts();
  const { projectId, resourceId, kind } = resource;
  const teamItem = isShared(resource);
  const title = teamItem ? "Save a private copy" : "Save as Only me";
  const offerTools = kind === "session" && readsToolCalls(resource.source);
  const [includeTools, setIncludeTools] = useState<boolean | null>(
    offerTools ? null : false,
  );
  const [preview, setPreview] = useState<PrivatePreview | null>(null);
  const [error, setError] = useState("");
  const [attempt, setAttempt] = useState(0);
  const [saving, setSaving] = useState(false);
  const open = useRef(true);
  useEffect(() => {
    open.current = true;
    return () => {
      open.current = false;
    };
  }, []);

  useEffect(() => {
    if (includeTools !== null || stale) return;
    let current = true;
    void invoke<{ includeToolCalls: boolean }>("settings_command", {
      action: "cloud-session-preferences",
      context: { user: accountId, service: serviceOrigin },
    })
      .then((saved) => {
        if (current) setIncludeTools(saved.includeToolCalls);
      })
      .catch((failure: unknown) => {
        if (current) setError(String(failure));
      });
    return () => {
      current = false;
    };
  }, [accountId, attempt, includeTools, serviceOrigin, stale]);

  useEffect(() => {
    if (includeTools === null || stale) return;
    let current = true;
    void invoke<PrivatePreview>("resource_command", {
      action: "preview-private-cloud",
      input: {
        accountId,
        serviceOrigin,
        projectId,
        resourceId,
        includeToolCalls: includeTools,
      },
    })
      .then((value) => {
        if (current) setPreview(value);
      })
      .catch((failure: unknown) => {
        if (current) setError(String(failure));
      });
    return () => {
      current = false;
    };
  }, [
    accountId,
    attempt,
    includeTools,
    projectId,
    resourceId,
    serviceOrigin,
    stale,
  ]);

  const refresh = () => {
    setPreview(null);
    setError("");
    setAttempt((value) => value + 1);
  };

  async function save() {
    if (!preview || stale || saving) return;
    setError("");
    setSaving(true);
    try {
      await invoke("resource_command", {
        action: "save-private-cloud",
        input: {
          accountId,
          serviceOrigin,
          projectId,
          resourceId,
          includeToolCalls: includeTools,
          snapshotHash: preview.snapshotHash,
          expectedRevision: preview.expectedRevision,
        },
      });
      onRefresh();
      if (open.current) {
        notify({ title: "Saved as Only me", kind: "success" });
        onClose();
      }
    } catch (failure) {
      setError(String(failure));
      onRefresh();
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      title={title}
      onClose={() => {
        if (!saving) onClose();
      }}
      onCloseAutoFocus={onCloseAutoFocus}
      closeDisabled={saving}
      error={
        stale
          ? "This item changed. Open its actions to review it again."
          : savingOff
            ? "The Owner turned off Only me saves for this project."
            : error
      }
      fullWidthError
      footer={
        <>
          {error && !stale && !savingOff && (
            <Button disabled={saving} onClick={refresh}>
              Refresh preview
            </Button>
          )}
          <Button
            variant="primary"
            disabled={!preview || stale || saving || savingOff}
            onClick={() => void save()}
          >
            {saving
              ? "Saving…"
              : !preview?.saved
                ? title
                : teamItem
                  ? "Update private copy"
                  : "Update Only me item"}
          </Button>
        </>
      }
    >
      <p>
        Only you and cloud connections you authorize can read this copy.{" "}
        {teamItem
          ? "The team’s item stays as it is."
          : "Your team can’t see it unless you share it."}
      </p>
      <p>
        <strong>{preview?.title ?? resource.title}</strong>
      </p>
      {preview && (
        <p>
          {preview.saved ? "Saved as Only me" : "Ready to save"}
          {" · "}
          {fileSize(preview.bytes)} before compression
        </p>
      )}
      {!preview && !error && !stale && <p role="status">Preparing preview…</p>}
      {offerTools && includeTools !== null && (
        <label>
          <Switch
            checked={includeTools}
            disabled={stale || saving}
            onChange={(event) => {
              setPreview(null);
              setError("");
              setIncludeTools(event.currentTarget.checked);
            }}
          />{" "}
          Include tool calls and results
        </label>
      )}
      {kind === "session" && !offerTools && (
        <p>
          Copies don’t include tool calls from {sourceName(resource.source)}{" "}
          sessions.
        </p>
      )}
      {preview?.files.length ? (
        <details>
          <summary>Review files ({preview.files.length})</summary>
          <ul>
            {preview.files.map((path) => (
              <li key={path}>{path}</li>
            ))}
          </ul>
        </details>
      ) : null}
    </Modal>
  );
}
