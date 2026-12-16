import { createRequestId } from "../../lib/request-id.js";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useLayoutEffect,
  useRef,
  useState,
} from "react";
import { isTauri } from "@tauri-apps/api/core";
import { invoke } from "../platform/product-command.js";
import { listen } from "@tauri-apps/api/event";
import { forgetShapes } from "skullet";
import type { ProjectSharing, Snapshot } from "../../types.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import { Switch } from "../ui/switch.js";
import { SegmentedControl } from "../ui/segmented-control.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { LoadingRegion } from "../ui/loading-region.js";
import {
  productAction,
  DesktopUsageScreen,
} from "../platform/desktop-usage.js";
import {
  legacySharing,
  ProjectSharingChoices,
} from "../projects/project-sharing.js";
import { useConnectProject } from "../projects/use-project-setup.js";
import {
  SettingsNavigation,
  type SettingsSection,
} from "./settings-navigation.js";
import { SettingsGeneral, SettingsFolder } from "./settings-sections.js";
import { SettingsDanger } from "./settings-danger.js";
import { SettingsDiagnostics } from "./settings-diagnostics.js";
import { SettingsDeviceScreen } from "./settings-devices.js";
import { SettingsHandoffs } from "./settings-handoffs.js";
import { SettingsProfile } from "./settings-profile.js";
import { SettingsMembers } from "./settings-members.js";
import { isConsumer } from "../access/knowledge-roles.js";
import { SettingsPermissions } from "./settings-permissions.js";
import {
  RevertInFlight,
  SettingsHeading,
  type SettingsEditor,
} from "./settings-shared.js";

import { SettingsUpdates } from "./settings-updates.js";
import { SettingsPrivateCloud } from "./settings-private-cloud.js";
import { SettingsPluginConnections } from "./settings-plugin-connections.js";
import { SettingsConnectionChanges } from "./settings-connection-changes.js";
import type { DesktopUpdates } from "../updates/use-desktop-updates.js";

export interface SettingsNavigationHandle {
  requestExit: (
    action: () => void,
    onGuardCloseAutoFocus?: (accepted: boolean) => void,
  ) => void;
  requestSection: (section: SettingsSection) => void;
  requestProject: (projectId: string, action: () => void) => void;
  requestProjectSection: (
    projectId: string,
    section: SettingsSection,
    onGuardCloseAutoFocus: (accepted: boolean) => void,
  ) => void;
}
type SharingEdit = {
  kind: keyof ProjectSharing;
  enabled: boolean;
  status: "saving" | "failed" | "saved";
};
type Destination =
  { section: SettingsSection; projectId: string } | (() => void) | "close";
const normalized = (section: SettingsSection) =>
  section === "folder" || section === "sharing" ? "general" : section;
function focusSection(panel: HTMLDivElement | null, section: SettingsSection) {
  if (section === "folder" || section === "sharing") {
    const anchor = panel?.querySelector<HTMLElement>(`#settings-${section}`);
    anchor?.scrollIntoView({ block: "start" });
    anchor?.querySelector("h3")?.focus({ preventScroll: true });
  } else {
    panel?.querySelector("h2")?.focus();
  }
}
const syncDraft = (state: Snapshot) => ({
  minutes: state.config ? String(state.config.syncMinutes ?? 5) : "",
  chosen: state.config?.syncMinutesChosen === true,
  background: state.background,
  memoryNewestEditWins: state.memoryNewestEditWins ?? true,
});

export const SettingsModal = forwardRef<
  SettingsNavigationHandle,
  {
    state: Snapshot;
    updates: DesktopUpdates;
    initialProjectId: string;
    initialSection?: SettingsSection;
    onSectionChange?: (section: SettingsSection) => void;
    busy: boolean;
    run: (action: () => Promise<unknown>) => Promise<void>;
    onSignedOut: () => void;
    onSharingSaved: (projectId: string, sharing: ProjectSharing) => void;
    onSyncActivity: (projectId: string) => void;
    onManage: (projectId: string, section: "requests" | "logs") => void;
    onViewInactiveProject: (projectId: string) => void;
    onClose: () => void;
  }
>(function SettingsModal(
  {
    state,
    updates,
    initialProjectId,
    initialSection = "account",
    onSectionChange,
    busy: workspaceBusy,
    run: workspaceRun,
    onSignedOut,
    onSharingSaved,
    onSyncActivity,
    onManage,
    onViewInactiveProject,
    onClose,
  },
  ref,
) {
  const [projectId, setProjectId] = useState(
    initialProjectId || state.projects[0]?.id || "",
  );
  const [section, setSection] = useState<SettingsSection>(
    normalized(initialSection),
  );
  const availableProject = state.projects.find((item) => item.id === projectId);
  const lastProject = useRef(availableProject);
  if (availableProject) lastProject.current = availableProject;
  const project =
    availableProject ??
    (lastProject.current?.id === projectId ? lastProject.current : undefined);
  const projectUnavailable = Boolean(project && !availableProject);
  const [nameDraft, setNameDraft] = useState<{
    value: string | null;
    revision: number;
    requestId: string;
    review?: { name: string; revision: number } | null;
  } | null>(null);
  const savedName =
    project?.role === "owner" ? project.name : (project?.localName ?? null);
  const name = nameDraft ? nameDraft.value : savedName;
  const nameDirty = nameDraft !== null && (name?.trim() ?? null) !== savedName;
  const [sharingEdit, setSharingEdit] = useState<SharingEdit | null>(null);
  const [sharingError, setSharingError] = useState("");
  const savedSharing = project?.sharing ?? legacySharing;
  const sharing =
    sharingEdit?.status === "saving"
      ? { ...savedSharing, [sharingEdit.kind]: sharingEdit.enabled }
      : savedSharing;
  const [sync, setSync] = useState(() => syncDraft(state)),
    [savedSync, setSavedSync] = useState(sync);
  const [serviceDirty, setServiceDirty] = useState(false),
    [draftVersion, setDraftVersion] = useState(0);
  const [pending, setPending] = useState<Destination | null>(null);
  const [leavingRevert, setLeavingRevert] = useState(false);
  const revertInFlight = useRef(false);
  const [focusTarget, setFocusTarget] = useState<{
    section: SettingsSection;
  } | null>(() =>
    initialSection === "folder" ||
    initialSection === "sharing" ||
    initialSection === "projects" ||
    initialSection === "handoffs"
      ? { section: initialSection }
      : null,
  );
  const guardCloseAutoFocus = useRef<(() => void) | undefined>(undefined);
  const [confirmation, setConfirmation] = useState<
    | {
        action:
          "disconnect" | "remove-source" | "reset-source-remote" | "signout";
        sourceId?: string;
      }
    | { action: "merge-source"; sourceId: string; targetSourceId: string }
    | null
  >(null);
  const [saving, setSaving] = useState(false),
    [folderBusy, setFolderBusy] = useState(false),
    [error, setError] = useState(""),
    [folderError, setFolderError] = useState(""),
    [notice, setNotice] = useState("");
  const editor = useRef<SettingsEditor>(null),
    locked = useRef(false),
    active = useRef(true),
    heading = useRef<HTMLDivElement>(null);
  const sharingFocus = useRef<HTMLElement | null>(null);
  const connectProject = useConnectProject();
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);
  useEffect(() => {
    forgetShapes();
  }, [projectId]);
  useLayoutEffect(() => {
    if (focusTarget) focusSection(heading.current, focusTarget.section);
  }, [focusTarget]);
  const scheduleDirty =
    sync.minutes !== savedSync.minutes ||
    sync.chosen !== savedSync.chosen ||
    sync.background !== savedSync.background;
  const syncDirty =
    scheduleDirty ||
    sync.memoryNewestEditWins !== savedSync.memoryNewestEditWins;
  const dirty = () =>
    revertInFlight.current ||
    (section === "general"
      ? nameDirty
      : section === "sync"
        ? syncDirty
        : serviceDirty || Boolean(editor.current?.dirty));
  const queued = state.outbox.filter(
    (item) => item.project === projectId,
  ).length;
  const queuedForConfirmation =
    confirmation?.action === "disconnect" && confirmation.sourceId
      ? (project?.sources?.find((source) => source.id === confirmation.sourceId)
          ?.queuedChanges ?? queued)
      : queued;
  const folderChangeBlocked =
    !availableProject ||
    (confirmation?.action !== "reset-source-remote" &&
      confirmation?.action !== "merge-source" &&
      queuedForConfirmation > 0);
  const projectMembers = project
    ? (state.governance?.find((entry) => entry.projectId === project.id)
        ?.catalog.members?.length ?? null)
    : null;
  const busy = workspaceBusy || saving;
  useEffect(() => {
    if (busy || sharingEdit?.status === "saving" || !sharingFocus.current)
      return;
    const frame = window.requestAnimationFrame(() => {
      const control = sharingFocus.current;
      sharingFocus.current = null;
      if (document.activeElement === document.body)
        control?.focus({ preventScroll: true });
    });
    return () => window.cancelAnimationFrame(frame);
  }, [busy, sharingEdit]);
  const syncMinutes = state.config?.syncMinutes;
  const syncMinutesChosen = state.config?.syncMinutesChosen === true;
  const movedToNewDefault =
    state.syncMinutesMigrated === true &&
    !syncMinutesChosen &&
    syncMinutes === 5;
  const background = state.background;
  const memoryNewestEditWins = state.memoryNewestEditWins ?? true;
  const hasConfig = Boolean(state.config);
  const syncUnavailable =
    !hasConfig || (scheduleDirty && sync.background === null);
  const [syncExtended, setSyncExtended] = useState(false);
  useEffect(() => {
    setSyncExtended(false);
    if (section !== "sync" || (hasConfig && background !== null)) return;
    const timer = window.setTimeout(() => setSyncExtended(true), 8000);
    return () => window.clearTimeout(timer);
  }, [section, hasConfig, background]);
  useEffect(() => {
    if (!syncDirty) {
      const next = {
        minutes: hasConfig ? String(syncMinutes ?? 5) : "",
        chosen: syncMinutesChosen,
        background,
        memoryNewestEditWins,
      };
      setSync(next);
      setSavedSync(next);
    }
  }, [
    syncMinutes,
    syncMinutesChosen,
    background,
    memoryNewestEditWins,
    syncDirty,
    hasConfig,
  ]);
  const run = async (
    action: () => Promise<unknown>,
    message = "",
    reportError = setError,
  ) => {
    if (locked.current || workspaceBusy) return false;
    locked.current = true;
    setSaving(true);
    setError("");
    setNotice("");
    try {
      await workspaceRun(action);
      if (active.current) setNotice(message);
      return true;
    } catch (error) {
      if (active.current) reportError(String(error));
      return false;
    } finally {
      locked.current = false;
      if (active.current) setSaving(false);
    }
  };
  const folderRun = async (action: () => Promise<unknown>) => {
    if (folderBusy || workspaceBusy) return false;
    setFolderBusy(true);
    setFolderError("");
    try {
      await workspaceRun(action);
      return true;
    } catch (error) {
      if (active.current) setFolderError(String(error));
      return false;
    } finally {
      if (active.current) setFolderBusy(false);
    }
  };
  const reset = () => {
    setSharingEdit(null);
    setSharingError("");
    setNameDraft(null);
    const preferences = syncDraft(state);
    setSync(preferences);
    setSavedSync(preferences);
    setServiceDirty(false);
    setDraftVersion((value) => value + 1);
    setError("");
    setFolderError("");
    setNotice("");
  };
  const selectSection = (id: string, next: SettingsSection) => {
    reset();
    setProjectId(id);
    setSection(normalized(next));
    onSectionChange?.(normalized(next));
    setFocusTarget({ section: next });
  };
  const navigate = (destination: Destination) => {
    setPending(null);
    editor.current?.discard();
    if (destination === "close") {
      onClose();
      return;
    }
    if (typeof destination === "function") {
      destination();
      return;
    }
    if (pending && !guardCloseAutoFocus.current)
      guardCloseAutoFocus.current = () =>
        focusSection(heading.current, destination.section);
    selectSection(destination.projectId, destination.section);
  };
  const request = (destination: Destination, onGuardClose?: () => void) => {
    if (locked.current || pending || confirmation) return;
    if (dirty()) {
      guardCloseAutoFocus.current = onGuardClose;
      setLeavingRevert(revertInFlight.current);
      setPending(() => destination);
    } else navigate(destination);
  };
  const requestNavigation: SettingsNavigationHandle["requestExit"] = (
    action,
    onGuardClose,
  ) => {
    let accepted = false;
    request(
      () => {
        accepted = true;
        action();
      },
      onGuardClose && (() => onGuardClose(accepted)),
    );
  };
  useImperativeHandle(ref, () => ({
    requestExit: requestNavigation,
    requestProject: (id, action) =>
      request(() => {
        reset();
        setProjectId(id);
        action();
      }),
    requestProjectSection: (id, next, onGuardClose) =>
      requestNavigation(() => selectSection(id, next), onGuardClose),
    requestSection: (next) => {
      if (normalized(next) !== section) request({ section: next, projectId });
      else if (next !== section) setFocusTarget({ section: next });
    },
  }));
  const settleRevert = (succeeded: boolean) => {
    if (!leavingRevert || pending === null) return;
    setLeavingRevert(false);
    if (!succeeded) setPending(null);
    else if (!dirty()) navigate(pending);
  };
  const exitGuard = useRef({ dirty, request, close: onClose, settleRevert });
  exitGuard.current = { dirty, request, close: onClose, settleRevert };
  const markReverting = useCallback((reverting: boolean, succeeded = true) => {
    const finished = revertInFlight.current && !reverting;
    revertInFlight.current = reverting;
    if (finished) exitGuard.current.settleRevert(succeeded);
  }, []);
  useEffect(() => {
    const unload = (event: BeforeUnloadEvent) => {
      if (exitGuard.current.dirty()) {
        event.preventDefault();
        event.returnValue = "";
      }
    };
    window.addEventListener("beforeunload", unload);
    if (!isTauri())
      return () => window.removeEventListener("beforeunload", unload);
    let disposed = false;
    const registration = listen<"close" | "quit">(
      "settings-close-requested",
      ({ payload }) => {
        exitGuard.current.request(() => {
          if (payload === "quit")
            window.removeEventListener("beforeunload", unload);
          void invoke("finish_settings_close", {
            quit: payload === "quit",
          })
            .then(() => {
              if (payload === "close") exitGuard.current.close();
            })
            .catch((error) => {
              window.addEventListener("beforeunload", unload);
              setError(String(error));
            });
        });
      },
    )
      .then(async (unlisten) => {
        if (disposed) {
          unlisten();
          return;
        }
        await invoke("guard_settings_close", { enabled: true });
        return unlisten;
      })
      .catch((error) => {
        if (!disposed)
          setError(
            `Couldn’t protect unsaved changes when closing. ${String(error)}`,
          );
      });
    return () => {
      disposed = true;
      window.removeEventListener("beforeunload", unload);
      void registration.then(async (unlisten) => {
        if (unlisten) {
          unlisten();
          await invoke("guard_settings_close", { enabled: false });
        }
      });
    };
  }, []);
  useEffect(() => {
    const escape = (event: KeyboardEvent) => {
      if (
        event.key === "Escape" &&
        !event.defaultPrevented &&
        !pending &&
        !confirmation
      ) {
        event.preventDefault();
        request("close");
      }
    };
    document.addEventListener("keydown", escape);
    return () => document.removeEventListener("keydown", escape);
  });
  async function saveSharing(kind: keyof ProjectSharing, enabled: boolean) {
    if (!availableProject || locked.current || workspaceBusy) return;
    sharingFocus.current =
      heading.current?.querySelector<HTMLElement>(
        `[data-sharing-kind="${kind}"] :is([role="combobox"], [role="switch"])`,
      ) ?? null;
    setSharingError("");
    setSharingEdit({ kind, enabled, status: "saving" });
    const record = productAction();
    let acknowledged = false;
    await run(
      async () => {
        const { sharing } = await invoke<{ sharing: ProjectSharing }>(
          "project_command",
          {
            action: "sharing-kind",
            input: { projectId, kind, enabled },
          },
        );
        acknowledged = true;
        onSharingSaved(projectId, sharing);
        record("settings_sharing_changed", kind, enabled);
      },
      "",
      (error) => {
        if (!acknowledged) setSharingError(error);
      },
    );
    if (active.current)
      setSharingEdit({
        kind,
        enabled,
        status: acknowledged ? "saved" : "failed",
      });
  }

  async function save() {
    if (
      projectUnavailable &&
      ["general", "permissions", "members"].includes(section)
    ) {
      setError(
        "This project is no longer available. Your draft is kept for copying.",
      );
      return false;
    }
    if (section === "account" || section === "permissions") {
      const record = productAction();
      return run(async () => {
        const result = await editor.current?.save();
        if (result !== true) {
          record("settings_save_failed", section);
          throw new Error(result ?? "This editor is unavailable.");
        }
      });
    }
    if (!dirty()) return true;
    const record = productAction();
    if (section === "general") {
      if (!project) {
        setError(
          "This project is no longer available. Your edits haven’t been saved.",
        );
        return false;
      }
      if (
        nameDirty &&
        name !== null &&
        (!name.trim() || name.trim().length > 100)
      ) {
        setError("Enter a project name from 1 to 100 characters.");
        return false;
      }
      if (
        nameDirty &&
        project.role === "owner" &&
        nameDraft &&
        (nameDraft.review !== undefined ||
          (project.lifecycleRevision ?? 0) !== nameDraft.revision)
      ) {
        if (nameDraft.review === undefined)
          setNameDraft({
            ...nameDraft,
            review: {
              name: project.name,
              revision: project.lifecycleRevision ?? 0,
            },
          });
        setError(
          "The project name changed. Review the latest name before saving.",
        );
        return false;
      }
      return run(async () => {
        try {
          await invoke("project_command", {
            action: project.role === "owner" ? "rename" : "local_name",
            input: {
              projectId,
              name: name?.trim() ?? null,
              ...(project.role === "owner" && nameDraft
                ? {
                    requestId: nameDraft.requestId,
                    expectedRevision: nameDraft.revision,
                  }
                : {}),
            },
          });
          record(
            project.role === "owner"
              ? "project_renamed"
              : "project_alias_changed",
          );
          if (active.current) setNameDraft(null);
        } catch (error) {
          if (active.current && String(error).includes("409:"))
            setNameDraft((draft) =>
              draft ? { ...draft, review: null } : draft,
            );
          record("settings_save_failed", "general");
          throw error;
        }
      }, "Changes saved.");
    }
    if (section === "sync") {
      if (syncUnavailable) {
        setError(
          "Sync preferences are unavailable. Try again after refreshing.",
        );
        return false;
      }
      const completed: string[] = [];
      return run(async () => {
        let setting: "sync_interval" | "background_sync" | "sync" = "sync";
        try {
          if (
            sync.minutes !== savedSync.minutes ||
            sync.chosen !== savedSync.chosen
          ) {
            setting = "sync_interval";
            if (!["1", "5", "15"].includes(sync.minutes))
              throw new Error("Choose one of the three sync intervals.");
            await invoke("configure", {
              config: {
                ...state.config,
                syncMinutes: Number(sync.minutes),
                syncMinutesChosen: true,
              },
            });
            if (sync.minutes !== savedSync.minutes)
              record(
                "settings_sync_interval_changed",
                ["1", "5", "15"].includes(savedSync.minutes)
                  ? savedSync.minutes
                  : "other",
                sync.minutes,
              );
            if (active.current)
              setSavedSync((current) => ({
                ...current,
                minutes: sync.minutes,
                chosen: sync.chosen,
              }));
            completed.push("Sync interval saved.");
          }
          if (sync.background !== savedSync.background) {
            setting = "background_sync";
            await invoke("background_agent", { enabled: sync.background });
            record(
              "settings_background_sync_changed",
              sync.background === true,
            );
            if (active.current)
              setSavedSync((current) => ({
                ...current,
                background: sync.background,
              }));
            completed.push("Background sync saved.");
          }
          if (sync.memoryNewestEditWins !== savedSync.memoryNewestEditWins) {
            setting = "sync";
            await invoke("settings_command", {
              action: "memory-newest-edit-wins",
              context: { user: state.user, service: state.config?.apiUrl },
              input: { enabled: sync.memoryNewestEditWins },
            });
            if (active.current)
              setSavedSync((current) => ({
                ...current,
                memoryNewestEditWins: sync.memoryNewestEditWins,
              }));
          }
        } catch (error) {
          record("settings_save_failed", setting);
          throw new Error(`${completed.join(" ")} ${String(error)}`.trim(), {
            cause: error,
          });
        }
      }, "Sync preferences saved.");
    }
    return false;
  }
  async function confirm() {
    if (confirmation?.action === "signout") {
      if (await run(() => invoke("sign_out"))) onSignedOut();
    } else if (confirmation) {
      if (folderChangeBlocked) {
        setFolderError(
          "Finish syncing queued changes before changing source folders.",
        );
        return;
      }
      if (confirmation.action === "merge-source") {
        const { sourceId, targetSourceId } = confirmation;
        const merged = await folderRun(() =>
          invoke("project_command", {
            action: "merge-source",
            input: { projectId, sourceId, targetSourceId },
          }),
        );
        if (merged) {
          setConfirmation(null);
          setNotice(
            "Source folders merged. Shared history and access were kept.",
          );
        }
        return;
      }
      const saved = await folderRun(() =>
        confirmation.action === "remove-source" ||
        confirmation.action === "reset-source-remote"
          ? invoke("project_command", {
              action: confirmation.action,
              input: { projectId, sourceId: confirmation.sourceId },
            })
          : confirmation.sourceId
            ? invoke("disconnect_project_source", {
                id: projectId,
                sourceId: confirmation.sourceId,
              })
            : invoke("disconnect_project", { id: projectId }),
      );
      if (saved) {
        setConfirmation(null);
        setNotice(
          confirmation.action === "remove-source"
            ? "Source folder removed. Local files and previously shared content are kept."
            : confirmation.action === "reset-source-remote"
              ? "Saved Git repository cleared."
              : "Folder disconnected. Local files and shared content are kept.",
        );
      }
    }
  }
  const confirmationLabel =
    confirmation &&
    {
      disconnect: "Disconnect folder",
      "remove-source": "Remove source folder",
      "merge-source": "Merge source folders",
      "reset-source-remote": "Reset Git repository",
      signout: "Sign out",
    }[confirmation.action];
  return (
    <RevertInFlight.Provider value={markReverting}>
      <section className="settings-workspace" aria-label="Settings">
        <DesktopUsageScreen screen="settings_viewed" />
        <DesktopUsageScreen
          screen={
            section === "handoffs"
              ? undefined
              : `settings_section_viewed:${section}`
          }
        />
        <SettingsNavigation
          projects={state.projects}
          projectId={projectId}
          section={section}
          onSection={(next) => {
            if (next !== section) request({ section: next, projectId });
          }}
        />
        <div
          className="settings-panel"
          data-section={section}
          ref={heading}
          key={`${projectId}:${section}:${draftVersion}`}
        >
          {projectUnavailable &&
            ["general", "permissions", "members"].includes(section) && (
              <div>
                <p role="alert">
                  Access to {project!.name} is no longer available. Your draft
                  is read-only so you can copy it before leaving.
                </p>
                <textarea
                  className="settings-invite"
                  aria-label="Settings draft to copy"
                  readOnly
                  value={
                    section === "general"
                      ? (name ?? project!.name)
                      : (editor.current?.draftText?.() ?? "No unsaved text.")
                  }
                />
              </div>
            )}
          <fieldset
            className="settings-content"
            disabled={
              projectUnavailable &&
              ["general", "permissions", "members"].includes(section)
            }
          >
            {!project &&
            ["general", "members", "permissions"].includes(section) ? (
              <>
                <SettingsHeading
                  title={section[0].toUpperCase() + section.slice(1)}
                />
                <p>
                  {state.projects.length
                    ? "This project is no longer available. Choose another project."
                    : "Create or join a project to manage its settings."}
                </p>
              </>
            ) : (
              <>
                {section === "general" && project && (
                  <>
                    <SettingsHeading
                      title="General"
                      description="Project name, connected folders, and sharing."
                      action={
                        <Button
                          variant="primary"
                          disabled={busy || !nameDirty}
                          onClick={() => void save()}
                        >
                          {saving && sharingEdit?.status !== "saving" ? (
                            <>
                              <ActivityIndicator /> Saving…
                            </>
                          ) : (
                            "Save changes"
                          )}
                        </Button>
                      }
                    />
                    <SettingsGeneral
                      project={project}
                      name={name}
                      busy={busy}
                      onName={(value) => {
                        setNameDraft({
                          ...nameDraft,
                          value,
                          requestId: createRequestId(),
                          revision:
                            nameDraft?.revision ??
                            project.lifecycleRevision ??
                            0,
                        });
                        setError("");
                        setNotice("");
                      }}
                    />
                    {nameDraft?.review !== undefined && (
                      <div
                        className="settings-notice"
                        aria-label="Project name conflict"
                      >
                        <p>
                          The shared project name changed. Your draft is kept.
                        </p>
                        {nameDraft.review ? (
                          <>
                            <p>Your draft: {nameDraft.value}</p>
                            <p>Latest: {nameDraft.review.name}</p>
                            <div className="settings-inline-actions">
                              <Button
                                disabled={busy}
                                onClick={() => {
                                  setNameDraft(null);
                                  setError("");
                                }}
                              >
                                Use latest name
                              </Button>
                              <Button
                                disabled={busy}
                                onClick={() => {
                                  setNameDraft({
                                    value: nameDraft.value,
                                    revision: nameDraft.review!.revision,
                                    requestId: createRequestId(),
                                  });
                                  setError("");
                                }}
                              >
                                Keep my edit
                              </Button>
                            </div>
                          </>
                        ) : (
                          <Button
                            disabled={busy}
                            onClick={() =>
                              void run(async () => {
                                const result = await invoke<{
                                  projects: (Snapshot["projects"][number] & {
                                    revoked?: boolean;
                                    archivedAt?: string | null;
                                  })[];
                                }>("project_command", {
                                  action: "list",
                                  input: {},
                                });
                                const latest = result.projects.find(
                                  (item) =>
                                    item.id === projectId &&
                                    !item.revoked &&
                                    !item.archivedAt,
                                );
                                if (!latest)
                                  throw new Error(
                                    "This project is no longer available.",
                                  );
                                setNameDraft((draft) =>
                                  draft
                                    ? {
                                        ...draft,
                                        review: {
                                          name: latest.name,
                                          revision:
                                            latest.lifecycleRevision ?? 0,
                                        },
                                      }
                                    : draft,
                                );
                              })
                            }
                          >
                            Load latest name
                          </Button>
                        )}
                      </div>
                    )}
                    <section id="settings-folder" aria-label="Source folders">
                      <h3 tabIndex={-1}>Source Folder</h3>
                      <SettingsFolder
                        project={project}
                        state={state}
                        run={folderRun}
                        queued={queued}
                        busy={folderBusy || workspaceBusy}
                        onConnect={() =>
                          void folderRun(() => connectProject(projectId))
                        }
                        onDisconnect={() =>
                          setConfirmation({ action: "disconnect" })
                        }
                        onDisconnectSource={(sourceId) =>
                          setConfirmation({ action: "disconnect", sourceId })
                        }
                        onRemoveSource={(sourceId) =>
                          setConfirmation({ action: "remove-source", sourceId })
                        }
                        onMergeSource={(sourceId, targetSourceId) => {
                          setFolderError("");
                          setConfirmation({
                            action: "merge-source",
                            sourceId,
                            targetSourceId,
                          });
                        }}
                        onResetSourceRemote={(sourceId) =>
                          setConfirmation({
                            action: "reset-source-remote",
                            sourceId,
                          })
                        }
                        onSyncActivity={() =>
                          request(() => onSyncActivity(projectId))
                        }
                      />
                      {folderBusy && (
                        <p role="status">
                          <ActivityIndicator /> Updating source folders…
                        </p>
                      )}
                      {folderError && <p role="alert">{folderError}</p>}
                    </section>
                    <section id="settings-sharing" aria-label="Sharing">
                      <h3 tabIndex={-1}>Sharing</h3>
                      {isConsumer(project) && (
                        <p>
                          While you’re a consumer in this project, nothing is
                          shared from this Mac. These choices apply again if you
                          become a contributor.
                        </p>
                      )}
                      <ProjectSharingChoices
                        context="settings"
                        value={sharing}
                        disabled={busy}
                        onChange={(value, kind) =>
                          void saveSharing(kind, value[kind])
                        }
                      />
                      {sharingEdit?.status === "saving" && (
                        <p role="status">
                          <ActivityIndicator /> Saving sharing choice…
                        </p>
                      )}
                      {sharingEdit?.status === "saved" && (
                        <p role="status">Sharing choice saved.</p>
                      )}
                      {sharingEdit?.status === "failed" && (
                        <div className="settings-notice">
                          <p role="alert">
                            Couldn’t save the sharing choice. {sharingError}
                          </p>
                          <Button
                            disabled={busy}
                            onClick={() =>
                              void saveSharing(
                                sharingEdit.kind,
                                sharingEdit.enabled,
                              )
                            }
                          >
                            Retry sharing change
                          </Button>
                        </div>
                      )}
                    </section>
                  </>
                )}
                {section === "sync" && (
                  <>
                    <SettingsHeading
                      title="Sync & startup"
                      description="Applies to all projects on this Mac."
                      action={
                        <Button
                          variant="primary"
                          disabled={busy || !syncDirty || syncUnavailable}
                          onClick={() => void save()}
                        >
                          {saving && <ActivityIndicator />}
                          {saving ? "Saving…" : "Save changes"}
                        </Button>
                      }
                    />
                    <div className="settings-group settings-sync-group">
                      <div className="settings-row">
                        <div>
                          <h3>Sync interval</h3>
                          <p>How often Thencee checks for project updates.</p>
                          {sync.minutes &&
                            !["1", "5", "15"].includes(sync.minutes) && (
                              <p>
                                Current interval: {sync.minutes} minutes. Kept
                                until you choose a preset.
                              </p>
                            )}
                          {movedToNewDefault && !sync.chosen && (
                            <p>
                              Changed from 15 to 5 minutes, the new default.
                            </p>
                          )}
                        </div>
                        <LoadingRegion
                          id="settings-sync-interval"
                          label="Loading sync interval…"
                          data={hasConfig ? sync.minutes : null}
                          sample="5"
                          loading={!hasConfig}
                        >
                          {(minutes) => (
                            <SegmentedControl
                              label="Sync interval"
                              value={minutes}
                              options={[
                                { value: "1", label: "1 min" },
                                { value: "5", label: "5 min" },
                                { value: "15", label: "15 min" },
                              ]}
                              disabled={busy || !state.config}
                              onChange={(minutes) => {
                                setSync({
                                  ...sync,
                                  minutes,
                                  chosen: sync.chosen || movedToNewDefault,
                                });
                                setNotice("");
                              }}
                            />
                          )}
                        </LoadingRegion>
                      </div>
                      <div className="settings-row">
                        <div>
                          <h3>Background sync</h3>
                          <p>
                            Start at login and keep syncing when Thencee is
                            closed.
                          </p>
                        </div>
                        <LoadingRegion
                          id="settings-background"
                          label="Loading background sync preference…"
                          data={sync.background}
                          sample={false}
                          loading={sync.background === null}
                        >
                          {(background) => (
                            <Switch
                              aria-label="Background sync"
                              checked={background}
                              disabled={busy || sync.background === null}
                              onChange={(event) => {
                                setSync({
                                  ...sync,
                                  background: event.target.checked,
                                });
                                setNotice("");
                              }}
                            />
                          )}
                        </LoadingRegion>
                      </div>
                      <div className="settings-row">
                        <div>
                          <h3>Prefer newer memory edits</h3>
                          <p id="settings-memory-newest-edit-wins-hint">
                            When this Mac uploads a memory edit that Thencee
                            would otherwise hold, prefer the edit made later.
                          </p>
                        </div>
                        <Switch
                          aria-label="Prefer newer memory edits"
                          aria-describedby="settings-memory-newest-edit-wins-hint"
                          checked={sync.memoryNewestEditWins}
                          disabled={busy || !hasConfig}
                          onChange={(event) => {
                            setSync({
                              ...sync,
                              memoryNewestEditWins: event.target.checked,
                            });
                            setNotice("");
                          }}
                        />
                      </div>
                      <SettingsDiagnostics state={state} />
                    </div>
                    {syncExtended && (
                      <p>
                        Still checking preferences. You can use the other
                        settings.{" "}
                        <Button
                          size="sm"
                          disabled={busy}
                          onClick={() => void run(async () => {})}
                        >
                          Retry
                        </Button>
                      </p>
                    )}
                  </>
                )}
                {section === "updates" && <SettingsUpdates updates={updates} />}
                {section === "connections" && (
                  <>
                    <SettingsPluginConnections state={state} />
                    <SettingsPrivateCloud
                      key={JSON.stringify([state.user, state.config?.apiUrl])}
                      state={state}
                    />
                    <SettingsConnectionChanges
                      key={`changes:${JSON.stringify([state.user, state.config?.apiUrl])}`}
                      state={state}
                    />
                  </>
                )}
                {section === "devices" && (
                  <SettingsDeviceScreen state={state} />
                )}
                {section === "handoffs" && <SettingsHandoffs state={state} />}
                {section === "account" && (
                  <SettingsProfile
                    ref={editor}
                    state={state}
                    startSettingsSave={() => {
                      const record = productAction();
                      return () => record("settings_profile_saved");
                    }}
                    onSignedOut={onSignedOut}
                    onSignOut={() =>
                      request(() => setConfirmation({ action: "signout" }))
                    }
                    onStartService={(action) => request(action)}
                    run={run}
                    onServiceDirty={setServiceDirty}
                  />
                )}
                {section === "members" && project && (
                  <SettingsMembers
                    state={state}
                    project={project}
                    onReviews={() =>
                      request(() => onManage(projectId, "requests"))
                    }
                    onLogs={() => request(() => onManage(projectId, "logs"))}
                  />
                )}
                {section === "permissions" && project && (
                  <SettingsPermissions
                    ref={editor}
                    state={state}
                    project={project}
                    startSettingsSave={() => {
                      const record = productAction();
                      return () => record("permissions_policy_saved");
                    }}
                  />
                )}
              </>
            )}
            {error && <p role="alert">{error}</p>}
            {notice && <p role="status">{notice}</p>}
          </fieldset>
          {section === "general" && project && !projectUnavailable && (
            <SettingsDanger
              project={project}
              serviceUrl={state.config?.apiUrl}
              members={projectMembers}
              busy={busy}
              run={workspaceRun}
              onComplete={(message) => {
                request({ section: "projects", projectId });
                if (message) setNotice(message);
              }}
            />
          )}
          {section === "projects" && (
            <>
              <SettingsHeading title="Projects" />
              <SettingsDanger
                catalog={{
                  state,
                  onManage: (id) =>
                    request({ section: "general", projectId: id }),
                  onViewInactive: (id) =>
                    request(() => onViewInactiveProject(id)),
                }}
                serviceUrl={state.config?.apiUrl}
                members={null}
                busy={busy}
                run={workspaceRun}
                onComplete={() => setFocusTarget({ section: "projects" })}
              />
            </>
          )}
        </div>
      </section>
      {pending !== null && (
        <Modal
          title={
            leavingRevert
              ? "Leave before the revert finishes?"
              : serviceDirty
                ? "Discard service setup?"
                : "Save your changes?"
          }
          className="settings-confirm"
          onCloseAutoFocus={(event) => {
            const restore = guardCloseAutoFocus.current;
            if (!restore) return;
            event.preventDefault();
            guardCloseAutoFocus.current = undefined;
            restore();
          }}
          onClose={() => {
            if (!saving) setPending(null);
          }}
          size="compact"
          closeDisabled={saving}
          footer={
            <>
              <Button
                size="sm"
                disabled={saving}
                onClick={() => setPending(null)}
              >
                Stay
              </Button>
              <Button
                size="sm"
                disabled={saving}
                onClick={() => {
                  if (!leavingRevert && !editor.current?.pendingSave)
                    productAction()("settings_draft_discarded");
                  navigate(pending);
                }}
              >
                {leavingRevert || editor.current?.pendingSave
                  ? "Leave and check later"
                  : "Discard"}
              </Button>
              {!serviceDirty && !leavingRevert && (
                <Button
                  size="sm"
                  variant="primary"
                  disabled={saving}
                  onClick={() => {
                    const destination = pending;
                    void save().then((saved) => {
                      if (saved && active.current) navigate(destination);
                    });
                  }}
                >
                  {saving ? <ActivityIndicator /> : null}Save
                </Button>
              )}
            </>
          }
        >
          {leavingRevert && (
            <p>
              Some changes may already be reverted. To check, review the
              connection again.
            </p>
          )}
          {serviceDirty && <p>Your current service will stay connected.</p>}
          {editor.current?.pendingSave && (
            <p>
              The save may already have reached the service. Leave and check its
              outcome later.
            </p>
          )}
          {error && <p role="alert">{error}</p>}
        </Modal>
      )}
      {confirmation && (
        <Modal
          title={`${confirmationLabel}?`}
          className="settings-confirm"
          onClose={() => {
            if (!busy && !folderBusy) setConfirmation(null);
          }}
          size="compact"
          closeDisabled={busy || folderBusy}
          onCloseAutoFocus={(event) => {
            if (confirmation.action !== "merge-source") return;
            event.preventDefault();
            const options = [confirmation.sourceId, confirmation.targetSourceId]
              .map((id) =>
                heading.current?.querySelector<HTMLButtonElement>(
                  `[data-source-id="${CSS.escape(id)}"] button[aria-haspopup="menu"]`,
                ),
              )
              .find((button) => Boolean(button && !button.disabled));
            if (options) options.focus();
            else focusSection(heading.current, "folder");
          }}
          footer={
            <>
              <Button
                size="sm"
                disabled={busy || folderBusy}
                onClick={() => setConfirmation(null)}
              >
                Stay
              </Button>
              <Button
                size="sm"
                variant="primary"
                disabled={
                  busy ||
                  folderBusy ||
                  (confirmation.action !== "signout" && folderChangeBlocked)
                }
                onClick={() => void confirm()}
              >
                {(saving || folderBusy) && <ActivityIndicator />}
                {confirmationLabel}
              </Button>
            </>
          }
        >
          <p>
            {confirmation.action === "disconnect"
              ? "Disconnect this folder on this Mac? Local files and shared content are kept."
              : confirmation.action === "remove-source"
                ? `Remove ${project?.sources?.find((source) => source.id === confirmation.sourceId)?.name ?? "this source folder"} from the project? It will stop syncing on all Macs. Local files and previously shared content are kept.`
                : confirmation.action === "reset-source-remote"
                  ? "Clear the saved Git repository on all Macs? Disconnect any unwanted checkouts first. The next validated folder that syncs or connects can set the repository again. Local files and GitHub links are kept."
                  : confirmation.action === "merge-source"
                    ? `History from ${project?.sources?.find((source) => source.id === confirmation.sourceId)?.name ?? "the original source"} will appear under ${project?.sources?.find((source) => source.id === confirmation.targetSourceId)?.name ?? "the destination source"}. Existing access stays the same. New work uses the destination source.`
                    : "Projects and queued changes are kept. Sign in to this account again to resume sync. Assistants that connect through Hosted MCP are signed out too, so restart any that are open. Settings → Connections lists any you need to sign out yourself."}
          </p>
          {confirmation.action !== "signout"
            ? folderError && <p role="alert">{folderError}</p>
            : error && <p role="alert">{error}</p>}
        </Modal>
      )}
    </RevertInFlight.Provider>
  );
});
