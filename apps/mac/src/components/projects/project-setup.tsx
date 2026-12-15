import {
  ArrowRightIcon,
  FolderIcon,
  LogInIcon,
  PlusIcon,
  TriangleAlertIcon,
} from "lucide-react";
import { TextField } from "../ui/text-field.js";
import { Button } from "../ui/button.js";
import { EmptyState } from "../ui/empty-state.js";
import { Icon } from "../ui/icon.js";
import React, { useId, useLayoutEffect, useRef } from "react";
import { Modal } from "../ui/modal.js";
import { ProjectSharingChoices } from "./project-sharing.js";
import { SegmentedControl } from "../ui/segmented-control.js";
import type { ProjectSharing } from "../../types.js";
import type { useSourceFolders } from "./source-folders.js";
import { ProjectPicker } from "./project-picker.js";
import {
  folderDisplayName,
  useProjectDiscovery,
} from "./use-project-discovery.js";
import { joinErrorMessage } from "./project-invite.js";
import type { InviteDialog } from "./use-invite-preview.js";

export type ProjectSetupMode = "create" | "join";

export function ProjectSetupDialog({
  mode,
  value,
  busy,
  waiting = false,
  cancelling = false,
  onCancelWait,
  connectingFolders = false,
  folderError = "",
  error,
  onChange,
  onClose,
  onSubmit,
  selection,
  run,
  sharing,
  onSharingChange,
  invite,
  inviteService,
  serviceMismatch = false,
  onSwitchService,
  repositoryEnabled = false,
  sourceMode = "folder",
  onSourceMode,
}: {
  repositoryEnabled?: boolean;
  sourceMode?: "github" | "folder";
  onSourceMode?: (value: "github" | "folder") => void;
  mode: ProjectSetupMode;
  value: string;
  busy: boolean;
  waiting?: boolean;
  cancelling?: boolean;
  onCancelWait?: () => void;
  connectingFolders?: boolean;
  folderError?: string;
  error: string;
  onChange: (value: string) => void;
  onClose: () => void;
  onSubmit: () => void;
  selection: ReturnType<typeof useSourceFolders>;
  run: (action: () => Promise<unknown>) => void;
  sharing: ProjectSharing;
  onSharingChange: (value: ProjectSharing) => void;
  invite?: InviteDialog;
  inviteService?: string;
  serviceMismatch?: boolean;
  onSwitchService?: () => void;
}) {
  const creating = mode === "create";
  const showLocalPicker =
    creating && (sourceMode === "folder" || connectingFolders);
  const discovery = useProjectDiscovery({
    enabled: showLocalPicker,
    folderCandidates: selection.candidates,
  });
  const action = creating ? "Create project" : "Join project";
  const title = connectingFolders
    ? "Connect project folders"
    : creating
      ? action
      : (invite?.title ?? action);
  const duplicateFolder =
    showLocalPicker &&
    discovery.projects.some(
      (project) =>
        project.alreadyConnected && selection.folders.includes(project.path),
    );
  const problem =
    error ||
    invite?.error ||
    (duplicateFolder ? "Remove folders that are already connected." : "");
  const formId = useId();
  const fields = useRef<HTMLDivElement>(null);
  const cancel = useRef<HTMLButtonElement>(null);
  const submit = useRef<HTMLButtonElement>(null);
  const attachingFolders = busy && connectingFolders && !folderError;
  const status = cancelling
    ? "Cancelling…"
    : waiting
      ? `Waiting for sync to finish. Thencee will ${creating ? "create" : "join"} the project.`
      : attachingFolders
        ? "Connecting folders…"
        : "";
  useLayoutEffect(() => {
    if (waiting && !cancelling) cancel.current?.focus({ preventScroll: true });
    else if (busy) fields.current?.focus({ preventScroll: true });
    else if (folderError) submit.current?.focus({ preventScroll: true });
  }, [busy, cancelling, folderError, waiting]);
  const dismiss = waiting ? onCancelWait : busy ? undefined : onClose;
  return (
    <Modal
      onClose={() => dismiss?.()}
      title={title}
      size="wide"
      className={
        showLocalPicker
          ? "create-project-modal create-project-modal--discovery"
          : "create-project-modal"
      }
      closeLabel={
        connectingFolders
          ? "Close project folder setup"
          : creating
            ? "Close create project"
            : "Close join project"
      }
      closeDisabled={!dismiss || cancelling}
      footer={
        <>
          <p
            className="create-project-status"
            role="status"
            aria-label="Project setup progress"
          >
            {status}
          </p>
          <Button
            ref={cancel}
            size="sm"
            variant="tertiary"
            onClick={dismiss}
            disabled={!dismiss || cancelling}
          >
            {connectingFolders ? "Open project" : "Cancel"}
          </Button>
          <Button
            ref={submit}
            size="sm"
            form={formId}
            className="create-project-submit"
            type="submit"
            variant="primary"
            disabled={
              busy ||
              duplicateFolder ||
              (connectingFolders
                ? selection.folders.length === 0
                : !value.trim() || serviceMismatch || invite?.unavailable)
            }
          >
            {waiting
              ? "Waiting for sync…"
              : connectingFolders
                ? attachingFolders
                  ? "Connecting…"
                  : "Retry connection"
                : busy
                  ? creating
                    ? "Creating…"
                    : "Joining…"
                  : action}
          </Button>
        </>
      }
    >
      <form
        id={formId}
        className="create-project-form"
        onSubmit={(event) => {
          event.preventDefault();
          if (!submit.current?.disabled) onSubmit();
        }}
      >
        <div
          ref={fields}
          className="create-project-fields"
          aria-busy={busy}
          tabIndex={busy ? 0 : undefined}
        >
          {creating ? (
            <>
              <TextField
                label="Project name"
                icon={FolderIcon}
                autoFocus
                required
                maxLength={128}
                autoComplete="off"
                spellCheck={false}
                value={value}
                disabled={busy || connectingFolders}
                onChange={(event) => onChange(event.target.value)}
              />
              {repositoryEnabled && !connectingFolders && (
                <div className="repository-source-choice">
                  <span className="repository-source-choice-label">
                    Repository
                  </span>
                  <SegmentedControl
                    label="Repository source"
                    value={sourceMode}
                    options={[
                      { value: "github", label: "GitHub repository" },
                      { value: "folder", label: "Local folder" },
                    ]}
                    disabled={busy}
                    onChange={(value) => onSourceMode?.(value)}
                  />
                </div>
              )}
              {sourceMode === "github" && !connectingFolders ? (
                <p className="create-project-source-hint">
                  Choose an account and repository next.
                </p>
              ) : (
                <ProjectPicker
                  projects={discovery.projects}
                  selected={selection.folders}
                  selectionMode="multiple"
                  onToggle={(path, project) => {
                    const willSelect = !selection.folders.includes(path);
                    selection.toggle(path);
                    if (willSelect && !value.trim()) {
                      onChange(project.name || folderDisplayName(path));
                    }
                  }}
                  loading={discovery.loading}
                  busy={busy}
                  error={discovery.error}
                  incomplete={discovery.incomplete}
                  onRescan={() => void discovery.refresh()}
                  onScanParent={() => run(selection.scan)}
                  scanCount={selection.scanCount}
                  onBrowseFolders={() =>
                    run(async () => {
                      const picked = await discovery.browseFolders(true);
                      if (!picked.length) return;
                      selection.addPaths(picked);
                      if (!value.trim()) {
                        onChange(folderDisplayName(picked[0]));
                      }
                    })
                  }
                  onConnectGitHub={
                    repositoryEnabled && !connectingFolders
                      ? () => onSourceMode?.("github")
                      : undefined
                  }
                  disableConnected
                />
              )}
            </>
          ) : (
            <>
              <TextField
                label="Invite link or token"
                icon={LogInIcon}
                autoFocus
                required
                maxLength={2048}
                placeholder="https://…/join/…"
                autoComplete="off"
                spellCheck={false}
                value={value}
                disabled={busy}
                onChange={(event) => onChange(event.target.value)}
              />
              {invite?.expires && (
                <p className="create-project-source-hint">{invite.expires}</p>
              )}
            </>
          )}
          {!creating && inviteService && (
            <div className="project-invite-service" role="status">
              <p>Project service: {inviteService}</p>
              {serviceMismatch && (
                <>
                  <p>
                    Switch to this service and sign in to join. Your current
                    service’s projects stay saved.
                  </p>
                  <Button
                    variant="secondary"
                    disabled={busy}
                    onClick={onSwitchService}
                  >
                    Switch service and sign in
                  </Button>
                </>
              )}
            </div>
          )}
          {!connectingFolders && (
            <ProjectSharingChoices
              value={sharing}
              disabled={busy}
              onChange={onSharingChange}
            />
          )}
          {problem && (
            <div className="setup-error" role="alert">
              <TriangleAlertIcon size={16} aria-hidden="true" />
              <span>{creating ? problem : joinErrorMessage(problem)}</span>
            </div>
          )}
        </div>
        {folderError && (
          <div
            className="create-project-connection-error setup-error"
            role="alert"
            tabIndex={0}
          >
            <TriangleAlertIcon size={16} aria-hidden="true" />
            <span>
              Project created. Couldn’t connect the selected folders.{" "}
              {folderError}
            </span>
          </div>
        )}
      </form>
    </Modal>
  );
}

export function ProjectEmptyState({
  onCreate,
  onJoin,
}: {
  onCreate: () => void;
  onJoin: () => void;
}) {
  return (
    <section className="project-empty" aria-label="Project setup">
      <EmptyState
        illustration="project"
        size="workspace"
        title="Start with a project"
        description="Create a project or use an invite to join your team."
        actions={
          <>
            <Button onClick={onCreate} variant="primary" size="lg">
              <Icon icon={PlusIcon} />
              Add project
            </Button>
            <Button onClick={onJoin} variant="secondary" size="lg">
              <Icon icon={LogInIcon} />
              Join project
            </Button>
          </>
        }
      />
    </section>
  );
}

export function FolderConnectionPrompt({
  projectName,
  platform,
  busy,
  onConnect,
  repositories = false,
}: {
  projectName: string;
  platform?: string;
  busy: boolean;
  onConnect: () => void;
  repositories?: boolean;
}) {
  const headingId = useId();
  const title =
    platform === "windows" || platform === "linux"
      ? "Connect this device"
      : "Connect this Mac";
  return (
    <section className="folder-connection" aria-labelledby={headingId}>
      <div className="connection-symbol">
        <FolderIcon size={18} aria-hidden="true" />
      </div>
      <div className="min-w-0 flex-1">
        <h2 id={headingId}>{title}</h2>
        <p>
          {repositories ? (
            <>
              Clone or locate the repositories for{" "}
              <strong>{projectName}</strong> to sync files and open native
              sessions.
            </>
          ) : (
            <>
              Choose the local folder for <strong>{projectName}</strong> to sync
              files and open native sessions.
            </>
          )}
        </p>
      </div>
      <Button
        className="shrink-0"
        disabled={busy}
        onClick={onConnect}
        variant="primary"
        size="md"
      >
        {repositories ? "Connect repositories" : "Connect folder"}
        <Icon icon={ArrowRightIcon} />
      </Button>
    </section>
  );
}
