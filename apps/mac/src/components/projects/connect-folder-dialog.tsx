import React, { useState } from "react";
import { productAction, useDesktopFeature } from "../platform/desktop-usage.js";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import { ProjectPicker } from "./project-picker.js";
import { useProjectDiscovery } from "./use-project-discovery.js";

export function ConnectFolderDialog({
  projectId,
  projectName,
  sourceId,
  sourceName,
  defaultPath,
  onClose,
  onConnected,
  onConnectGitHub,
}: {
  projectId: string;
  projectName: string;
  sourceId?: string;
  sourceName?: string;
  defaultPath?: string;
  onClose: () => void;
  onConnected: () => Promise<void> | void;
  onConnectGitHub?: () => void;
}) {
  const relinking = Boolean(sourceId);
  const startFeature = useDesktopFeature();
  const discovery = useProjectDiscovery({
    enabled: true,
    projectId,
    sourceId,
  });
  const [selected, setSelected] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");

  const toggle = (path: string) => {
    setError("");
    if (relinking) {
      setSelected((previous) => (previous[0] === path ? [] : [path]));
      return;
    }
    setSelected((previous) =>
      previous.includes(path)
        ? previous.filter((item) => item !== path)
        : [...previous, path],
    );
  };

  const browse = async () => {
    setError("");
    productAction()("source_picker_opened");
    const picked = await discovery.browseFolders(!relinking, defaultPath);
    if (!picked.length) return;
    if (relinking) {
      setSelected([picked[0]]);
    } else {
      setSelected((previous) => [...new Set([...previous, ...picked])]);
    }
  };

  const submit = async () => {
    if (!selected.length) return;
    setBusy(true);
    setError("");
    const recordConnected = startFeature("feature:source_connected");
    try {
      const connected = await invoke<boolean>("connect_project_sources", {
        id: projectId,
        paths: selected,
        sourceId,
      });
      if (connected === true) recordConnected();
      await onConnected();
      onClose();
    } catch (caught) {
      setError(String(caught).replace(/^Error:\s*/, ""));
    } finally {
      setBusy(false);
    }
  };

  const title = relinking
    ? `Relink ${sourceName ?? "folder"}`
    : `Connect folder to ${projectName}`;

  return (
    <Modal
      title={title}
      size="wide"
      onClose={busy ? () => {} : onClose}
      closeDisabled={busy}
      error={error}
      footer={
        <div className="connect-folder-modal__footer-actions">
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
            disabled={busy || selected.length === 0}
            onClick={() => void submit()}
          >
            {busy
              ? "Connecting…"
              : relinking
                ? "Relink folder"
                : "Connect folder"}
          </Button>
        </div>
      }
    >
      <p className="connect-folder-modal__hint">
        {relinking
          ? "Choose the moved folder on this Mac to resume syncing without losing project history."
          : "Pick a recent workspace or browse to connect any folder on this Mac."}
      </p>
      <ProjectPicker
        projects={discovery.projects}
        selected={selected}
        selectionMode={relinking ? "single" : "multiple"}
        onToggle={(path) => toggle(path)}
        loading={discovery.loading}
        busy={busy}
        error={discovery.error}
        incomplete={discovery.incomplete}
        onRescan={() => void discovery.refresh()}
        onBrowseFolders={() => void browse()}
        onConnectGitHub={relinking ? undefined : onConnectGitHub}
        disableConnected
      />
    </Modal>
  );
}
