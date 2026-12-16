import { FolderIcon, SearchIcon } from "lucide-react";
import { useState } from "react";
import { invoke } from "../platform/product-command.js";
import { open } from "@tauri-apps/plugin-dialog";
import { Button } from "../ui/button.js";
import { folderDisplayName } from "./use-project-discovery.js";

export interface FolderCandidate {
  name: string;
  path: string;
}

export function useSourceFolders() {
  const [candidates, setCandidates] = useState<FolderCandidate[]>([]);
  const [folders, setFolders] = useState<string[]>([]);
  const [scanCount, setScanCount] = useState<number>();
  const merge = (items: FolderCandidate[]) =>
    setCandidates((previous) => [
      ...new Map(
        [...previous, ...items].map((item) => [item.path, item]),
      ).values(),
    ]);
  const choose = async () => {
    const picked = await open({
      directory: true,
      multiple: true,
      title: "Add source folders",
    });
    const paths = typeof picked === "string" ? [picked] : (picked ?? []);
    merge(
      paths.map((path) => ({
        path,
        name: folderDisplayName(path),
      })),
    );
    setFolders((previous) => [...new Set([...previous, ...paths])]);
  };
  const scan = async () => {
    const path = await open({
      directory: true,
      multiple: false,
      title: "Scan a parent folder for repositories",
    });
    if (typeof path !== "string") return;
    const found = await invoke<FolderCandidate[]>("scan_project_folders", {
      path,
    });
    merge(found);
    setScanCount(found.length);
  };
  const toggle = (path: string) =>
    setFolders((previous) =>
      previous.includes(path)
        ? previous.filter((item) => item !== path)
        : [...previous, path],
    );
  const addPaths = (paths: string[]) => {
    if (!paths.length) return;
    merge(
      paths.map((path) => ({
        path,
        name: folderDisplayName(path),
      })),
    );
    setFolders((previous) => [...new Set([...previous, ...paths])]);
  };
  const clear = () => {
    setCandidates([]);
    setFolders([]);
    setScanCount(undefined);
  };
  return {
    candidates,
    folders,
    choose,
    scan,
    toggle,
    addPaths,
    clear,
    scanCount,
  };
}

export function SourceScanStatus({ count }: { count?: number }) {
  return (
    <p
      className={count === 0 ? "source-scan-message" : "sr-only"}
      role="status"
    >
      {count === 0
        ? "No repositories found inside this folder."
        : count === 1
          ? "1 repository found."
          : count !== undefined && `${count} repositories found.`}
    </p>
  );
}

export function SourceFolders({
  selection,
  busy,
  run,
  folderNotes,
  folderResults,
  blockedFolders,
}: {
  selection: ReturnType<typeof useSourceFolders>;
  busy: boolean;
  run: (action: () => Promise<unknown>) => void;
  folderNotes?: Record<string, string>;
  folderResults?: Record<string, { error?: string }>;
  blockedFolders?: ReadonlySet<string>;
}) {
  const { scanCount } = selection;
  return (
    <div className="source-folder-selection">
      <div className="source-folders-heading">
        <h3>Source folders</h3>
      </div>
      <div className="actions">
        <Button
          disabled={busy}
          variant="secondary"
          onClick={() => run(selection.choose)}
        >
          <FolderIcon size={16} />
          Add folders
        </Button>
        <Button
          disabled={busy}
          variant="tertiary"
          onClick={() => run(selection.scan)}
        >
          <SearchIcon size={16} />
          Scan parent folder
        </Button>
      </div>
      <SourceScanStatus count={scanCount} />
      {selection.candidates.length > 0 && (
        <div className="source-folder-list" role="group" aria-label="Folders">
          {selection.candidates.map((candidate) => {
            const result = folderResults?.[candidate.path];
            const note = folderNotes?.[candidate.path];
            const blocked = blockedFolders?.has(candidate.path);
            return (
              <label
                className="source-folder-row"
                key={candidate.path}
                title={candidate.path}
              >
                <input
                  type="checkbox"
                  checked={
                    !blocked && selection.folders.includes(candidate.path)
                  }
                  disabled={busy}
                  aria-disabled={blocked || undefined}
                  onClick={
                    blocked ? (event) => event.preventDefault() : undefined
                  }
                  onChange={() => {
                    if (!blocked) selection.toggle(candidate.path);
                  }}
                />
                <span className="source-folder-name">
                  {candidate.name}
                  <span className="source-folder-path">{candidate.path}</span>
                  {folderResults ? (
                    <span className="source-folder-result" role="status">
                      {result ? (result.error ?? "Connected") : note}
                    </span>
                  ) : (
                    note && <span className="source-folder-path">{note}</span>
                  )}
                </span>
              </label>
            );
          })}
        </div>
      )}
    </div>
  );
}
