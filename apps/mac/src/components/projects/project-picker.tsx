import {
  FolderOpenIcon,
  GitBranchIcon,
  RefreshCwIcon,
  SearchIcon,
  TerminalIcon,
  TriangleAlertIcon,
} from "lucide-react";
import React, { useMemo, useState } from "react";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { TextField } from "../ui/text-field.js";
import { UpdatedTime } from "../ui/updated-time.js";
import type { DiscoveredProject } from "./project-discovery-types.js";
import {
  formatRelativeActivity,
  partitionDiscoveredProjects,
} from "./use-project-discovery.js";
import { SourceLabel } from "./source-label.js";
import "./project-picker.css";

function validActivityTime(value?: number): number {
  return typeof value === "number" &&
    value > 0 &&
    value <= 8_640_000_000_000_000
    ? value
    : 0;
}

function OnboardingActivity({
  project,
  now,
}: {
  project: DiscoveredProject;
  now: Date;
}) {
  const sessions = project.sessions ?? 0;
  const lastActive = validActivityTime(project.lastActiveAt);
  const exactCount = project.sessionsPartial === false;
  if (!sessions && !lastActive) return null;
  return (
    <span className="onboarding-flow__activity">
      {sessions > 0 && (
        <span>
          {sessions}
          {exactCount ? "" : "+"}{" "}
          {sessions === 1 && exactCount ? "session" : "sessions"}
        </span>
      )}
      {lastActive > 0 && (
        <UpdatedTime
          value={new Date(lastActive).toISOString()}
          now={now}
          label="Last active"
        />
      )}
    </span>
  );
}

export function ProjectPicker({
  projects,
  selected,
  selectionMode = "multiple",
  variant = "default",
  onToggle,
  onToggleVisible,
  loading = false,
  busy = false,
  error = "",
  incomplete = false,
  onRescan,
  onBrowseFolders,
  onConnectGitHub,
  showSelectAll = false,
  disableConnected = false,
  searchPlaceholder = "Search by project name or folder",
  emptyMessage = "No recent projects found. Browse folders to choose any folder on this Mac.",
  className = "",
}: {
  projects: readonly DiscoveredProject[];
  selected: readonly string[];
  selectionMode?: "single" | "multiple";
  variant?: "default" | "onboarding";
  onToggle: (path: string, project: DiscoveredProject) => void;
  onToggleVisible?: (paths: string[]) => void;
  loading?: boolean;
  busy?: boolean;
  error?: string;
  incomplete?: boolean;
  onRescan?: () => void;
  onBrowseFolders?: () => void;
  onConnectGitHub?: () => void;
  showSelectAll?: boolean;
  disableConnected?: boolean;
  searchPlaceholder?: string;
  emptyMessage?: string;
  className?: string;
}) {
  const [search, setSearch] = useState("");
  const [showAll, setShowAll] = useState(variant === "onboarding");
  const [now] = useState(() => Date.now());
  const nowDate = useMemo(() => new Date(now), [now]);
  const onboarding = variant === "onboarding";

  const { visible, totalCount, hiddenCount, searching } = useMemo(
    () => partitionDiscoveredProjects(projects, search, showAll, now),
    [projects, search, showAll, now],
  );

  const selectableVisiblePaths = useMemo(
    () =>
      visible
        .filter(
          (project) =>
            project.readable !== false &&
            (!disableConnected || !project.alreadyConnected),
        )
        .map((project) => project.path),
    [visible, disableConnected],
  );

  const allVisibleSelected =
    selectableVisiblePaths.length > 0 &&
    selectableVisiblePaths.every((path) => selected.includes(path));

  const sectionLabel = searching
    ? `Matches (${visible.length})`
    : showAll
      ? `All discovered (${totalCount})`
      : "Recent projects";

  return (
    <div className={`project-picker ${className}`.trim()}>
      <TextField
        type="search"
        icon={SearchIcon}
        aria-label="Search projects"
        placeholder={searchPlaceholder}
        value={search}
        disabled={busy}
        onChange={(event) => setSearch(event.target.value)}
      />

      {incomplete && (
        <div className="project-picker__notice" role="status">
          <span className="project-picker__notice-copy">
            <TriangleAlertIcon size={14} aria-hidden="true" />
            <span>Some history couldn’t be scanned.</span>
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

      {error && (
        <div className="project-picker__notice" role="alert">
          <span className="project-picker__notice-copy">
            <TriangleAlertIcon size={14} aria-hidden="true" />
            <span>{error}</span>
          </span>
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
          {showSelectAll && selectionMode === "multiple" && onToggleVisible && (
            <Button
              size="sm"
              variant="tertiary"
              disabled={busy || !selectableVisiblePaths.length}
              onClick={() => onToggleVisible(selectableVisiblePaths)}
            >
              {allVisibleSelected
                ? searching
                  ? "Unselect visible"
                  : "Unselect all"
                : searching
                  ? "Select visible"
                  : "Select all"}
            </Button>
          )}
        </div>
      </div>

      {loading && projects.length === 0 ? (
        <div className="project-picker__loading" role="status">
          <ActivityIndicator />
          <span>Scanning recent projects…</span>
        </div>
      ) : (
        <div
          className={
            onboarding
              ? "onboarding-flow__project-list"
              : "project-picker__list"
          }
        >
          {visible.length === 0 ? (
            <p
              className={
                onboarding
                  ? "onboarding-flow__no-results"
                  : "project-picker__empty"
              }
            >
              {searching ? "No projects match this search." : emptyMessage}
            </p>
          ) : (
            visible.map((project) => {
              const isSelected = selected.includes(project.path);
              const isDisabled =
                busy ||
                project.readable === false ||
                (disableConnected && Boolean(project.alreadyConnected));
              const primaryLabel = project.repository ?? project.name;
              if (onboarding) {
                return (
                  <label
                    className="onboarding-flow__project"
                    key={project.path}
                  >
                    <input
                      type="checkbox"
                      checked={!isDisabled && isSelected}
                      disabled={isDisabled}
                      onChange={() => onToggle(project.path, project)}
                    />
                    <span className="onboarding-flow__project-details">
                      <strong title={primaryLabel}>{primaryLabel}</strong>
                      <small title={project.path}>{project.displayPath}</small>
                    </span>
                    <span className="onboarding-flow__tools">
                      {project.sources.map((tool) => (
                        <span className="onboarding-flow__tool" key={tool}>
                          {tool === "pi" ? (
                            <TerminalIcon size={16} aria-label="Pi" />
                          ) : (
                            <img
                              src={`${import.meta.env.BASE_URL}onboarding/tool-${tool}.png`}
                              srcSet={`${import.meta.env.BASE_URL}onboarding/tool-${tool}@2x.png 2x`}
                              width={28}
                              height={28}
                              alt={tool === "claude" ? "Claude Code" : "Codex"}
                            />
                          )}
                        </span>
                      ))}
                    </span>
                    {project.readable === false ? (
                      <span>Needs access</span>
                    ) : (
                      <OnboardingActivity project={project} now={nowDate} />
                    )}
                  </label>
                );
              }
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
                    checked={!isDisabled && isSelected}
                    disabled={isDisabled}
                    onChange={() => onToggle(project.path, project)}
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

      {(onBrowseFolders || onConnectGitHub) && (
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
    </div>
  );
}
