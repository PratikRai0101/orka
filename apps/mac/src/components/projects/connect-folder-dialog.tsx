import React, { useState } from "react";
import { useProductAction } from "../platform/desktop-usage.js";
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
  const allowConnectedPath = relinking ? defaultPath : undefined;
  const startProductAction = useProductAction();
  const discovery = useProjectDiscovery({
    enabled: true,
    projectId,
    sourceId,
    allowConnectedPath,
  });
  const [selected, setSelected] = useState<string[]>([]);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const duplicateFolder = discovery.projects.some(
    (project) =>
      project.alreadyConnected &&
      project.path !== allowConnectedPath &&
      selected.includes(project.path),
  );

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
    startProductAction()("source_picker_opened");
    try {
      const picked = await discovery.browseFolders(!relinking, defaultPath);
      if (!picked.length) return;
      if (relinking) {
        setSelected([picked[0]]);
      } else {
        setSelected((previous) => [...new Set([...previous, ...picked])]);
      }
    } catch (caught) {
      setError(String(caught).replace(/^Error:\s*/, ""));
    }
  };

  const submit = async () => {
    if (!selected.length) return;
    setBusy(true);
    setError("");
    const record = startProductAction();
    try {
      const connected = await invoke<boolean>("connect_project_sources", {
        id: projectId,
        paths: selected,
        sourceId,
      });
      if (connected) record("source_connected");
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
      error={
        error ||
        (duplicateFolder ? "Remove folders that are already connected." : "")
      }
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
            disabled={busy || duplicateFolder || selected.length === 0}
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
      {relinking && (
        <p className="connect-folder-modal__hint">
          Choose the folder’s new location to resume syncing.
        </p>
      )}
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
        allowConnectedPath={allowConnectedPath}
      />
    </Modal>
  );
}
