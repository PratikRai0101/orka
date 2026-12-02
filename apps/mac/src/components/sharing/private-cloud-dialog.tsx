import { useEffect, useRef, useState } from "react";
import type { ProjectResource } from "../../types.js";
import { invoke } from "../platform/product-command.js";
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
  onClose,
  onCloseAutoFocus,
}: {
  resource: ProjectResource;
  accountId: string | null | undefined;
  serviceOrigin: string | undefined;
  stale: boolean;
  onClose: () => void;
  onCloseAutoFocus: (event: Event) => void;
}) {
  const { notify } = useToasts();
  const { projectId, resourceId, kind } = resource;
  const [includeTools, setIncludeTools] = useState<boolean | null>(
    kind === "session" ? null : false,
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
        if (current) setIncludeTools(saved.includeToolCalls === true);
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
      if (open.current) {
        notify({ title: "Saved to Private Cloud", kind: "success" });
        onClose();
      }
    } catch (failure) {
      setError(String(failure));
    } finally {
      setSaving(false);
    }
  }

  return (
    <Modal
      title="Save to Private Cloud"
      onClose={() => {
        if (!saving) onClose();
      }}
      onCloseAutoFocus={onCloseAutoFocus}
      closeDisabled={saving}
      error={
        stale
          ? "This item changed. Open its actions to review it again."
          : error
      }
      footer={
        <>
          {error && !stale && (
            <Button disabled={saving} onClick={refresh}>
              Refresh preview
            </Button>
          )}
          <Button
            variant="primary"
            disabled={!preview || stale || saving}
            onClick={() => void save()}
          >
            {saving
              ? "Saving…"
              : preview?.saved
                ? "Update cloud copy"
                : "Save to Private Cloud"}
          </Button>
        </>
      }
    >
      <p>
        Your Orka account and cloud connections you authorize can read this
        copy. Team sharing is managed separately.
      </p>
      <p>
        <strong>{preview?.title ?? resource.title}</strong>
      </p>
      {preview && (
        <p>
          {preview.saved ? "Saved to Private Cloud" : "Ready to save"}
          {" · "}
          {fileSize(preview.bytes)} before compression
        </p>
      )}
      {!preview && !error && !stale && <p role="status">Preparing preview…</p>}
      {kind === "session" && includeTools !== null && (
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
