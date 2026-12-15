import {
  FolderOpenIcon,
  GitBranchIcon,
  RefreshCwIcon,
  SearchIcon,
  ScanSearchIcon,
  TriangleAlertIcon,
} from "lucide-react";
import React, { useMemo, useState } from "react";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { TextField } from "../ui/text-field.js";
import type { DiscoveredProject } from "./project-discovery-types.js";
import {
  folderDisplayName,
  formatRelativeActivity,
  partitionDiscoveredProjects,
} from "./use-project-discovery.js";
import { SourceLabel } from "./source-label.js";
import { SourceScanStatus } from "./source-folders.js";
import "./project-picker.css";

export function ProjectPicker({
  projects,
  selected,
  selectionMode = "multiple",
  onToggle,
  loading = false,
  busy = false,
  error = "",
  incomplete = false,
  onRescan,
  onBrowseFolders,
  onScanParent,
  scanCount,
  onConnectGitHub,
  disableConnected = false,
  allowConnectedPath,
  searchPlaceholder = "Search by project name or folder",
  emptyMessage = "No recent projects found. Browse folders to choose any folder on this Mac.",
}: {
  projects: readonly DiscoveredProject[];
  selected: readonly string[];
  selectionMode?: "single" | "multiple";
  onToggle: (path: string, project: DiscoveredProject) => void;
  loading?: boolean;
  busy?: boolean;
  error?: string;
  incomplete?: boolean;
  onRescan?: () => void;
  onBrowseFolders?: () => void;
  onScanParent?: () => void;
  scanCount?: number;
  onConnectGitHub?: () => void;
  disableConnected?: boolean;
  allowConnectedPath?: string;
  searchPlaceholder?: string;
  emptyMessage?: string;
}) {
  const [search, setSearch] = useState("");
  const [showAll, setShowAll] = useState(false);
  const [now] = useState(() => Date.now());

  const { visible, totalCount, hiddenCount, searching } = useMemo(() => {
    const listed = new Set(projects.map((project) => project.path));
    const missing: DiscoveredProject[] = selected
      .filter((path) => !listed.has(path))
      .map((path) => ({
        path,
        displayPath: path,
        name: folderDisplayName(path),
        sources: [],
        folderPick: true,
      }));
    return partitionDiscoveredProjects(
      [...missing, ...projects],
      search,
      showAll,
      now,
    );
  }, [projects, selected, search, showAll, now]);

  const isSelectable = (project: DiscoveredProject) =>
    selected.includes(project.path) ||
    (project.readable !== false &&
      (!disableConnected ||
        !project.alreadyConnected ||
        project.path === allowConnectedPath));
  const sectionLabel = searching
    ? `Matches (${visible.length})`
    : showAll
      ? `All discovered (${totalCount})`
      : "Recent projects";

  return (
    <div className="project-picker">
      <TextField
        type="search"
        icon={SearchIcon}
        aria-label="Search projects"
        placeholder={searchPlaceholder}
        value={search}
        disabled={busy}
        onChange={(event) => setSearch(event.target.value)}
        onKeyDown={(event) => {
          if (event.key === "Enter") event.preventDefault();
        }}
      />

      {(incomplete || error) && (
        <div
          className="project-picker__notice"
          role={error ? "alert" : "status"}
        >
          <span className="project-picker__notice-copy">
            <TriangleAlertIcon size={14} aria-hidden="true" />
            <span>{error || "Some history couldn’t be scanned."}</span>
          </span>
          {onRescan && (
            <Button
              size="sm"
              variant="tertiary"
              disabled={busy || loading}
              onClick={onRescan}
            >
              <Icon icon={RefreshCwIcon} />
              Rescan
            </Button>
          )}
        </div>
      )}

      <div className="project-picker__header">
        <span className="project-picker__section-label" aria-live="polite">
          {sectionLabel}
        </span>
        <div className="project-picker__header-actions">
          {!searching && hiddenCount > 0 && (
            <Button
              size="sm"
              variant="tertiary"
              disabled={busy}
              onClick={() => setShowAll(true)}
            >
              All discovered ({totalCount})
            </Button>
          )}
          {!searching && showAll && totalCount > 0 && (
            <Button
              size="sm"
              variant="tertiary"
              disabled={busy}
              onClick={() => setShowAll(false)}
            >
              Recent projects
            </Button>
          )}
        </div>
      </div>

      {loading && projects.length === 0 && selected.length === 0 ? (
        <div className="project-picker__loading" role="status">
          <ActivityIndicator />
          <span>Scanning recent projects…</span>
        </div>
      ) : (
        <div className="project-picker__list" aria-hidden={busy || undefined}>
          {visible.length === 0 ? (
            <p className="project-picker__empty">
              {searching ? "No projects match this search." : emptyMessage}
            </p>
          ) : (
            visible.map((project) => {
              const isSelected = selected.includes(project.path);
              const unavailable = !isSelectable(project);
              const isDisabled = busy || unavailable;
              const primaryLabel = project.repository ?? project.name;
              const activity = formatRelativeActivity(
                project.lastActiveAt,
                now,
              );
              return (
                <label
                  key={project.path}
                  className={`project-picker__row${isSelected ? " project-picker__row--selected" : ""}${isDisabled ? " project-picker__row--disabled" : ""}`}
                >
                  <input
                    type={selectionMode === "single" ? "radio" : "checkbox"}
                    name={
                      selectionMode === "single"
                        ? "project-picker-choice"
                        : undefined
                    }
                    checked={isSelected}
                    disabled={busy}
                    aria-disabled={unavailable || undefined}
                    onClick={(event) => {
                      if (unavailable) event.preventDefault();
                    }}
                    onChange={() => {
                      if (!unavailable) onToggle(project.path, project);
                    }}
                  />
                  <span className="project-picker__details">
                    <span className="project-picker__title-row">
                      <span
                        className="project-picker__name"
                        title={primaryLabel}
                      >
                        {primaryLabel}
                      </span>
                      {project.matchHint && (
                        <span className="project-picker__badge project-picker__badge--match">
                          Suggested match
                        </span>
                      )}
                      {project.alreadyConnected && (
                        <span className="project-picker__badge">
                          {project.connectedProjectName
                            ? `Connected to ${project.connectedProjectName}`
                            : "Connected"}
                        </span>
                      )}
                      {project.readable === false && (
                        <span className="project-picker__badge project-picker__badge--warn">
                          Needs access
                        </span>
                      )}
                      {(project.worktrees ?? 0) > 0 && (
                        <span className="project-picker__badge">
                          {project.worktrees}{" "}
                          {project.worktrees === 1 ? "worktree" : "worktrees"}
                        </span>
                      )}
                    </span>
                    <span className="project-picker__path" title={project.path}>
                      {project.displayPath}
                    </span>
                  </span>
                  <span className="project-picker__meta">
                    {project.sources.length > 0 && (
                      <span className="project-picker__sources">
                        {project.sources.map((source) => (
                          <SourceLabel key={source} source={source} />
                        ))}
                      </span>
                    )}
                    {activity ? (
                      <span className="project-picker__activity">
                        {activity}
                      </span>
                    ) : project.registered ? (
                      <span className="project-picker__activity">
                        Registered
                      </span>
                    ) : null}
                  </span>
                </label>
              );
            })
          )}
        </div>
      )}

      {(onBrowseFolders || onScanParent || onConnectGitHub) && (
        <div className="project-picker__footer-actions">
          {onBrowseFolders && (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={onBrowseFolders}
            >
              <Icon icon={FolderOpenIcon} />
              Browse folders
            </Button>
          )}
          {onScanParent && (
            <Button
              size="sm"
              variant="tertiary"
              disabled={busy}
              onClick={() => {
                setSearch("");
                onScanParent();
              }}
            >
              <Icon icon={ScanSearchIcon} />
              Scan parent folder
            </Button>
          )}
          {onConnectGitHub && (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy}
              onClick={onConnectGitHub}
            >
              <Icon icon={GitBranchIcon} />
              Connect GitHub
            </Button>
          )}
        </div>
      )}
      {onScanParent && <SourceScanStatus count={scanCount} />}
    </div>
  );
}
