import {
  ArchiveIcon,
  ArrowLeftIcon,
  FolderIcon,
  FolderOpenIcon,
  LinkIcon,
  PencilIcon,
  SettingsIcon,
  ShieldUserIcon,
  Trash2Icon,
  UsersIcon,
} from "lucide-react";
import {
  activeSources,
  hasConnectedSource,
  repositoryLabel,
  repositoryLabelSuffix,
  repositorySourceId,
} from "./components/projects/project-sources.js";
import React, {
  lazy,
  Suspense,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { motion, useReducedMotion } from "motion/react";
import { spring } from "./lib/springs.js";
import { ResourceMenuProvider } from "./components/library/resource-menu.js";
import {
  productAction,
  DesktopUsageProvider,
  DesktopUsageScreen,
  type ProductScreen,
} from "./components/platform/desktop-usage.js";
import type { ItemMenuAction } from "./components/ui/item-menu.js";
import type { IconGlyph } from "./components/ui/icons.js";
import { useWebViewMenuPolicy } from "./hooks/use-web-view-menu-policy.js";
import { isMemoryConflict } from "./lib/features.js";
import { isTauri } from "@tauri-apps/api/core";
import { onboardingEvents } from "./components/platform/onboarding-events.js";
import { invoke } from "./components/platform/product-command.js";
import { listen } from "@tauri-apps/api/event";
import { Modal } from "./components/ui/modal.js";
import { SettingsUpdates } from "./components/settings/settings-updates.js";
import { SettingsPluginConnections } from "./components/settings/settings-plugin-connections.js";
import {
  revealSignOuts,
  signOutNotice,
  type PluginHost,
} from "./components/settings/settings-plugin-updates.js";
import type { WorkspaceResource as Resource } from "./types.js";
import type { ProjectPage, ProjectResource, Snapshot } from "./types.js";
import {
  MembersPage,
  type ManagementSection,
} from "./components/access/members-page.js";
import { RequestAccess } from "./components/access/request-access.js";
import { GovernanceDialog } from "./components/access/governance-dialog.js";
import { SkillReviewOverlay } from "./components/skills/skill-review-overlay.js";
import { Icon } from "./components/ui/icon.js";
import { Button } from "./components/ui/button.js";
import { ProjectHome } from "./components/workspace/project-home.js";
import {
  ProjectNavigation,
  ProjectPicker,
  projectLabel,
} from "./components/workspace/project-navigation.js";
import { InactiveProject } from "./components/projects/inactive-project.js";
import {
  changeProjectArchive,
  SettingsDanger,
} from "./components/settings/settings-danger.js";
import {
  FolderConnectionPrompt,
  ProjectEmptyState,
  ProjectSetupDialog,
} from "./components/projects/project-setup.js";
import { ConnectFolderDialog } from "./components/projects/connect-folder-dialog.js";
import { ResourceIndex } from "./components/library/resource-index.js";
import {
  ReviewsPage,
  type ReviewSelection,
  type ReviewsView,
} from "./components/sharing/reviews-page.js";
import { ReviewStepper } from "./components/sharing/review-stepper.js";
import { PrivateCaptureNotice } from "./components/settings/private-capture-notice.js";
import { SessionFilesNotice } from "./components/sharing/session-files-notice.js";
import { RepositoryConnections } from "./components/projects/repository-connections.js";
import { useBackgroundRepositoryAccess } from "./components/projects/use-repositories.js";
import { GlobalSkillImport } from "./components/skills/global-skill-import.js";
import {
  resourceDisplayTitle,
  displayText,
  sessionFallbackTitle,
} from "./components/library/resource-presentation.js";
import {
  SettingsModal,
  type SettingsNavigationHandle,
} from "./components/settings/settings-modal.js";
import {
  settingsSections,
  type SettingsSection,
} from "./components/settings/settings-navigation.js";
import { SidebarQuickAccess } from "./components/workspace/sidebar-quick-access.js";
import { Inbox } from "./components/inbox/inbox.js";
import {
  useOpenInboxCount,
  useRefreshInbox,
} from "./components/inbox/use-inbox.js";
import { Onboarding } from "./components/onboarding/onboarding.js";
import { HomeSetup } from "./components/onboarding/home-setup.js";
import { firstSyncPill } from "./components/onboarding/model.js";
import { SyncPill } from "./components/ui/onboarding/sync-pill.js";
import { SignIn } from "./components/account/sign-in.js";
import {
  OnboardingButton,
  OnboardingCentred,
  OnboardingShell,
} from "./components/ui/onboarding/shell.js";
import { SyncMenu } from "./components/sync/sync-menu.js";
import {
  SidebarUpdate,
  useDesktopUpdates,
} from "./components/updates/desktop-updates.js";
import { WorkspaceHeader } from "./components/workspace/workspace-header.js";
import {
  bindingProjectId,
  bindingResourceId,
  projectAttention,
  type AttentionItem,
} from "./components/sync/sync-attention.js";
import type { SyncPanelAction } from "./components/sync/sync-panel-model.js";
import { skillReviewState } from "./components/skills/skill-review-state.js";
import {
  skillStatus,
  type IndexStatus,
} from "./components/skills/skill-status.js";
import { listStatus } from "./components/library/list-status.js";
import { useDeepLinks } from "./components/platform/use-deep-links.js";
import { PluginAuthorization } from "./components/connectors/plugin-authorization.js";
import { parseProjectInvite } from "./components/projects/project-invite.js";
import { useIndexFilters } from "./components/library/use-index-filters.js";
import { defaultIndexFilters } from "./components/library/index-pages.js";
import {
  useResourceView,
  type ResourceComparison,
} from "./components/reader/use-resource-view.js";
import {
  useSkillSummaries,
  skillSummaryKey,
} from "./components/skills/use-skill-summaries.js";
import {
  useSessionTitleCache,
  useSessionTitles,
} from "./components/sessions/use-session-titles.js";
import { useLocalResources } from "./components/library/use-local-resources.js";
import { resourceCatalog } from "./components/library/resource-catalog.js";
import { useWorkspace } from "./components/workspace/use-workspace.js";
import {
  WorkspaceCache,
  WorkspaceCacheProvider,
} from "./components/platform/workspace-cache.js";
import { useAccount } from "./components/account/use-account.js";
import { MemberNamesProvider } from "./components/access/member-names.js";
import { LoadingProvider } from "./components/ui/loading-region.js";
import {
  useConnectProject,
  useProjectSetup,
} from "./components/projects/use-project-setup.js";
import {
  ToastProvider,
  ToastViewport,
  useToastNavigation,
  useToastNotice,
  useToasts,
} from "./components/ui/toasts.js";

const ResourceDetail = lazy(() =>
  import("./components/reader/resource-detail.js").then(
    ({ ResourceDetail }) => ({
      default: ResourceDetail,
    }),
  ),
);

const pageLabels: Record<ProjectPage, string> = {
  home: "home",
  members: "Manage",
  reviews: "reviews",
  memory: "memories",
  skill: "skills",
  session: "sessions",
  plan: "plans",
};

const projectUsageScreens: Record<ProjectPage, ProductScreen> = {
  home: "project_home_viewed",
  session: "resource_list_viewed:session",
  memory: "resource_list_viewed:memory",
  skill: "resource_list_viewed:skill",
  plan: "resource_list_viewed:plan",
  reviews: "review_list_viewed",
  members: "project_logs_viewed",
};

export function App() {
  useWebViewMenuPolicy();
  const workspace = useWorkspace();
  if (!workspace.hasSnapshot && workspace.refreshError && !isTauri())
    return (
      <main className="app-startup" data-tauri-drag-region>
        <div className="app-startup__content">
          <p className="content-message" role="alert">
            Thencee loads your workspace in the desktop app.
            {import.meta.env.DEV && (
              <>
                {" "}
                On macOS, run{" "}
                <code className="whitespace-nowrap">
                  bun run dev:profile
                </code>{" "}
                from this repository.
              </>
            )}
          </p>
          {import.meta.env.DEV && (
            <a
              className="content-message underline"
              href="/onboarding-preview.html"
            >
              Open the onboarding preview
            </a>
          )}
        </div>
      </main>
    );
  if (!workspace.hasSnapshot)
    return (
      <OnboardingShell
        centred
        frame={workspace.refreshError ? "startup_failed" : "startup_loading"}
      >
        {workspace.refreshError ? (
          <OnboardingCentred
            title="Thencee couldn’t start"
            lines={
              <p className="ob-centred__line" role="alert">
                {workspace.refreshError}
              </p>
            }
          >
            <OnboardingButton
              variant="primary"
              wide
              onClick={() => {
                onboardingEvents.control("startup", "try_again");
                void workspace.refresh().catch(() => {});
              }}
            >
              Try again
            </OnboardingButton>
          </OnboardingCentred>
        ) : (
          <div role="status">
            <OnboardingCentred title="Opening Thencee" />
          </div>
        )}
      </OnboardingShell>
    );
  return (
    <WorkspaceCacheProvider state={workspace.state}>
      <LoadingProvider
        scope={JSON.stringify([
          workspace.state.profile,
          workspace.state.user,
          workspace.state.config?.apiUrl,
        ])}
      >
        <ToastProvider
          scope={JSON.stringify([
            workspace.state.profile,
            workspace.state.user,
            workspace.state.config?.apiUrl,
            workspace.project,
          ])}
        >
          <MemberNamesProvider
            state={workspace.state}
            projectId={workspace.project}
          >
            <DesktopUsageProvider state={workspace.state}>
              <WorkspaceApp workspace={workspace} />
            </DesktopUsageProvider>
          </MemberNamesProvider>
        </ToastProvider>
      </LoadingProvider>
    </WorkspaceCacheProvider>
  );
}

function WorkspaceApp({
  workspace,
}: {
  workspace: ReturnType<typeof useWorkspace>;
}) {
  const {
    state,
    project,
    setProject,
    error,
    setError,
    busy,
    act,
    run,
    refresh,
    refreshQueue,
    queue,
    refreshError,
    errorFeedback,
    actionNotice,
  } = workspace;
  const { notify, queue: toasts } = useToasts();
  const toastShowing = toasts.length > 0;
  const workspaceScope = WorkspaceCache.scope(state);
  const [inboxScope, setInboxScope] = useState<string | null>(null);
  const [inboxHeaderActions, setInboxHeaderActions] =
    useState<HTMLDivElement | null>(null);
  const inboxOpen = inboxScope === workspaceScope;
  const firstSync = firstSyncPill(state.onboarding);
  const inboxAccount =
    state.user && state.config?.apiUrl
      ? { accountId: state.user, serviceOrigin: state.config.apiUrl }
      : null;
  const openInboxCount = useOpenInboxCount(inboxAccount);
  const refreshInbox = useRefreshInbox();
  const updates = useDesktopUpdates(workspaceScope, state.user);
  const account = useAccount(state.config, !state.user);
  useBackgroundRepositoryAccess(state);
  const [repositorySetup, setRepositorySetup] = useState("");
  const [connectDialog, setConnectDialog] = useState<{
    projectId: string;
    projectName: string;
    scope: string;
  } | null>(null);
  const activeConnectDialog =
    connectDialog?.scope === workspaceScope ? connectDialog : null;
  const connectProject = useConnectProject();
  const setup = useProjectSetup(
    setProject,
    setError,
    state.config?.apiUrl,
    (id) => setRepositorySetup(id),
    state.projects,
    workspaceScope,
  );
  const [sidebarCollapsed, setSidebarCollapsed] = useState(false);
  const reducedMotion = useReducedMotion();
  const [sidebarInstant, setSidebarInstant] = useState(false);
  const [tab, setTab] = useState<ProjectPage>("home");
  const [resource, setResource] = useState("");
  const [comparison, setComparison] = useState<{
    resourceId: string;
    target: ResourceComparison;
  } | null>(null);
  const [returnFocus, setReturnFocus] = useState("");
  const clearReturnFocus = useCallback(() => setReturnFocus(""), []);
  const [settings, setSettings] = useState<SettingsSection | null>(null);
  const [connectorRequest, setConnectorRequest] = useState<{
    requestId: string;
    scope: string;
  } | null>(null);
  const closeConnectorRequest = useCallback(
    () => setConnectorRequest(null),
    [],
  );
  const [settingsProject, setSettingsProject] = useState<string | null>(null);
  useEffect(() => {
    if (!settings) setSettingsProject(null);
  }, [settings]);
  const settingsNavigation = useRef<SettingsNavigationHandle>(null);
  const projectPickerTrigger = useRef<HTMLButtonElement>(null);
  const focusInactiveBack = useRef<string | null>(null);
  const focusSettingsTrigger = useCallback(() => {
    document
      .querySelector<HTMLButtonElement>(
        '.sidebar-bottom button[aria-label="Settings"]',
      )
      ?.focus();
  }, []);
  const [projectLifecycle, setProjectLifecycle] = useState<{
    id: string;
    scope: string;
    action: "archive" | "delete";
  } | null>(null);
  const lifecycleTarget =
    projectLifecycle?.scope === workspaceScope
      ? state.projects.find(
          (item) => item.id === projectLifecycle.id && item.role === "owner",
        )
      : undefined;
  useEffect(() => {
    if (!projectLifecycle) return;
    if (!lifecycleTarget) {
      setProjectLifecycle(null);
      return;
    }
    const { action } = projectLifecycle;
    if (action === "delete") return;
    setProjectLifecycle(null);
    void act(() => changeProjectArchive(lifecycleTarget, action), {
      successTitle: "Project archived",
      errorTitle: "Couldn’t archive project",
    });
  }, [act, projectLifecycle, lifecycleTarget]);
  const deleteTarget =
    projectLifecycle?.action === "delete" ? lifecycleTarget : undefined;
  const leaveSettings = (
    action: () => void,
    onGuardCloseAutoFocus?: (accepted: boolean) => void,
  ) => {
    if (settings && settingsNavigation.current)
      settingsNavigation.current.requestExit(() => {
        setSettings(null);
        action();
      }, onGuardCloseAutoFocus);
    else action();
  };
  const requestProjectLifecycle = (
    id: string,
    action: NonNullable<typeof projectLifecycle>["action"],
  ) =>
    leaveSettings(
      () => setProjectLifecycle({ id, scope: workspaceScope, action }),
      (accepted) => {
        if (!accepted || action !== "delete")
          projectPickerTrigger.current?.focus();
      },
    );
  const openProjectSettings = (id: string, section: SettingsSection) => {
    if (section === "folder") projectPickerTrigger.current?.focus();
    if (settings && settingsNavigation.current) {
      settingsNavigation.current.requestProjectSection(
        id,
        section,
        (accepted) => {
          if (!accepted) projectPickerTrigger.current?.focus();
        },
      );
    } else {
      setSettingsProject(id);
      setSettings(section);
    }
  };
  const openSettings = useCallback((section: SettingsSection) => {
    if (settingsNavigation.current)
      settingsNavigation.current.requestSection(section);
    else setSettings(section);
  }, []);
  const canApproveConnector = Boolean(state.user);
  const countedReconnect = useRef<string | null>(null);
  const activeConnectorRequest =
    connectorRequest?.scope === workspaceScope ? connectorRequest : null;
  useEffect(() => {
    if (busy || activeConnectorRequest) return;
    let stopped = false;
    let timer: number | undefined;
    const dialogOpen = () => !!document.querySelector('[role="dialog"]');
    const notifyConnections = (
      title: string,
      id: string,
      reveal?: () => void,
    ) =>
      notify({
        title,
        placement: "bottom-right",
        action: {
          label: settingsSections.connections.label,
          onClick: () => {
            reveal?.();
            openSettings("connections");
          },
        },
        onDismiss: () => {
          void invoke("plugin_connection_attention", {
            allowPrompt: false,
            reportedNotice: id,
          }).catch(() => {});
        },
      });
    const poll = async () => {
      try {
        if (document.hidden || !document.hasFocus() || dialogOpen()) return;
        const attention = await invoke<{
          requestId?: string;
          signOuts?: { id: string; hosts: PluginHost[] };
          reconnect?: { id: string; name: string };
        } | null>("plugin_connection_attention", {
          allowPrompt: canApproveConnector,
        });
        if (stopped || document.hidden || !document.hasFocus() || !attention)
          return;
        if (attention.requestId && !dialogOpen()) {
          setConnectorRequest({
            requestId: attention.requestId,
            scope: workspaceScope,
          });
        } else if (attention.signOuts && !toastShowing) {
          const { id, hosts } = attention.signOuts;
          notifyConnections(signOutNotice(hosts), id, revealSignOuts);
        } else if (attention.reconnect && !toastShowing) {
          const { id, name } = attention.reconnect;
          if (countedReconnect.current !== id) {
            countedReconnect.current = id;
            productAction()("connector_reconnect_failed");
          }
          notifyConnections(`${name} couldn’t reconnect to Thencee`, id);
        }
      } catch {
        // Connector discovery can continue once the native broker is available.
      } finally {
        if (!stopped) timer = window.setTimeout(() => void poll(), 1000);
      }
    };
    void poll();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [
    activeConnectorRequest,
    busy,
    canApproveConnector,
    notify,
    openSettings,
    toastShowing,
    workspaceScope,
  ]);
  const manualUpdateCheck = useRef(() => {});
  manualUpdateCheck.current = () => {
    openSettings("updates");
    void updates.check(true);
  };
  useEffect(() => {
    if (!isTauri()) return;
    let disposed = false;
    let stop: (() => void) | undefined;
    void listen("check-for-updates", () => manualUpdateCheck.current())
      .then((unlisten) => {
        if (disposed) unlisten();
        else stop = unlisten;
      })
      .catch(() => {});
    return () => {
      disposed = true;
      stop?.();
    };
  }, []);
  const [syncOpen, setSyncOpen] = useState(false);
  const [syncDetailsRequest, setSyncDetailsRequest] = useState(0);
  const showSyncDetails = useCallback(() => {
    setSyncDetailsRequest((request) => request + 1);
    setSyncOpen(true);
  }, []);
  const syncStatusTrigger = useRef<HTMLButtonElement>(null);
  const projectScope = JSON.stringify([workspaceScope, project]);
  const [reviewsDestination, setReviewsDestination] = useState<{
    scope: string;
    view: ReviewsView;
    request: symbol;
  } | null>(null);
  useEffect(() => {
    setReviewsDestination((current) =>
      current && current.scope !== projectScope ? null : current,
    );
  }, [projectScope]);
  const consumeReviewsDestination = useCallback((request: symbol) => {
    setReviewsDestination((current) =>
      current?.request === request ? null : current,
    );
  }, []);
  const [reviewState, setReview] = useState<{
    scope: string;
    selection: ReviewSelection;
  } | null>(null);
  const [governance, setGovernance] = useState<{
    resource: string;
    mode?: "incoming" | "outgoing";
  } | null>(null);
  const openManagement = useCallback(
    (
      section: ManagementSection = "members",
      view: ReviewsView = "open",
      targetProject = project,
    ) => {
      if (section === "members") {
        if (settingsNavigation.current)
          settingsNavigation.current.requestSection("members");
        else setSettings("members");
        return;
      }
      setReviewsDestination(
        section === "requests"
          ? {
              scope: JSON.stringify([workspaceScope, targetProject]),
              view,
              request: Symbol(),
            }
          : null,
      );
      setSettings(null);
      setInboxScope(null);
      setTab(section === "requests" ? "reviews" : "members");
      setReview(null);
      setResource("");
    },
    [project, workspaceScope],
  );
  useToastNavigation(
    useCallback(
      (destination) => {
        const navigate = () => {
          setSettings(null);
          setGovernance(null);
          if (destination === "requests") openManagement("requests");
          else showSyncDetails();
        };
        if (settingsNavigation.current)
          settingsNavigation.current.requestExit(navigate);
        else navigate();
      },
      [openManagement, showSyncDetails],
    ),
  );
  const setNotice = useToastNotice();
  useEffect(() => {
    if (actionNotice) setNotice(actionNotice.title);
  }, [actionNotice, setNotice]);
  const index = useIndexFilters(projectScope);
  const inactiveProject = state.inactive?.find((item) => item.id === project);
  const selectedProject =
    state.projects.find((p) => p.id === project) ?? inactiveProject;
  const review =
    !settings &&
    !inboxOpen &&
    !inactiveProject &&
    tab === "reviews" &&
    reviewState?.scope === projectScope
      ? reviewState.selection
      : null;
  const repositorySetupProject = state.projects.find(
    (item) => item.id === repositorySetup,
  );
  const unconnectedRepositories =
    activeSources(repositorySetupProject?.sources).filter(
      (source) =>
        source.repository &&
        (!source.path || source.folderState === "reconnect"),
    ) ?? [];
  const alreadyConnectedRepositories = Boolean(
    activeSources(repositorySetupProject?.sources).some(
      (source) => source.repository,
    ) && unconnectedRepositories.length === 0,
  );
  useEffect(() => {
    if (alreadyConnectedRepositories) setRepositorySetup("");
  }, [alreadyConnectedRepositories]);
  const repositories = useMemo(() => {
    const sources = selectedProject?.sources ?? [];
    return activeSources(sources).map((source) => ({
      ...source,
      label: source.name + repositoryLabelSuffix(sources, source),
    }));
  }, [selectedProject?.sources]);
  const collectionFilters =
    tab === "home" || tab === "members" || tab === "reviews"
      ? undefined
      : index.filters[tab];
  const filters = useMemo(
    () => ({ ...defaultIndexFilters, ...collectionFilters }),
    [collectionFilters],
  );
  const projectPath = selectedProject?.path;
  const localCatalog = useLocalResources({
    scope: workspaceScope,
    project: inactiveProject ? undefined : selectedProject,
    page: tab,
    user: state.user,
    serviceOrigin: state.config?.apiUrl,
    syncMinutes: state.config?.syncMinutes,
  });
  const catalogResources = useMemo<ProjectResource[]>(() => {
    const onlyMe = new Set(state.privateItems);
    return resourceCatalog(state.resources, [
      ...(state.localSkills ?? []),
      ...localCatalog.resources,
    ]).map((item) => {
      const sources =
        state.projects.find((project) => project.id === item.projectId)
          ?.sources ?? [];
      return {
        ...item,
        repositoryName: repositoryLabel(sources, item.sourceId),
        repositorySourceId: repositorySourceId(sources, item.sourceId),
        ...(onlyMe.has(item.resourceId) && { onlyMe: true as const }),
      };
    });
  }, [
    state.resources,
    state.localSkills,
    state.privateItems,
    localCatalog.resources,
    state.projects,
  ]);
  const resources = useMemo(
    () =>
      catalogResources.filter(
        (r) => r.projectId === project && r.kind === tab && !r.deleted,
      ),
    [catalogResources, project, tab],
  );
  const titleCache = useSessionTitleCache(workspaceScope);
  const sessionTitles = useSessionTitles(
    resources,
    tab === "session",
    titleCache,
  );
  const skillSummaries = useSkillSummaries(resources, workspaceScope);
  const displayTitle = useCallback(
    (item: Resource) =>
      displayText(
        item.kind === "session"
          ? sessionFallbackTitle(
              sessionTitles.previews[item.resourceId]?.title || item.title,
            )
          : (item.kind === "skill" &&
              skillSummaries[skillSummaryKey(item)]?.name) ||
              resourceDisplayTitle(item.title, projectPath),
      ),
    [sessionTitles.previews, skillSummaries, projectPath],
  );
  const conflicted = useMemo(
    () =>
      new Set(
        state.conflicts
          .filter((c) => c.candidate.projectId === project)
          .map((c) => c.resourceId),
      ),
    [state.conflicts, project],
  );
  const sharedConflict = conflicted.has(resource)
    ? state.resources.find(
        (r) =>
          r.resourceId === resource &&
          r.projectId === project &&
          r.kind === "session",
      )
    : undefined;
  // Item actions use the catalog identity. Conflict reads use the preserved
  // versions, including a shared deletion with a still-pending candidate.
  const selected = sharedConflict?.deleted
    ? sharedConflict
    : (catalogResources.find(
        (r) =>
          r.resourceId === resource && r.projectId === project && !r.deleted,
      ) ?? sharedConflict);
  const readingResource = selected?.oversizedLocalSession
    ? selected
    : (sharedConflict ?? selected);
  const view = useResourceView(
    resource,
    state.user ? readingResource : undefined,
    state.conflicts,
    workspaceScope,
    state.deviceId,
    selected?.oversizedLocalSession ? sharedConflict : undefined,
  );
  useEffect(() => {
    if (comparison && selected?.resourceId === comparison.resourceId) {
      if (comparison.target === "changes") view.setChanges(true);
      else view.setPreview(comparison.target.conflictId);
      setComparison(null);
    }
  }, [comparison, selected?.resourceId, view]);
  const openDeepLink = (link: URL) => {
    if (link.hostname === "connectors") {
      openSettings("connections");
      return;
    }
    if (link.hostname === "auth") {
      void act(() => account.complete(link.href));
      return;
    }
    const navigate = () => {
      if (link.hostname === "join") {
        try {
          parseProjectInvite(link.href);
          setup.show("join", link.href);
        } catch (error) {
          setError(String(error));
        }
      }
      if (link.hostname === "project") {
        const [id, resourceId] = link.pathname.split("/").filter(Boolean);
        setInboxScope(null);
        setProject(id);
        if (resourceId) setResource(resourceId);
        else {
          setResource("");
          view.setPreview("");
        }
      }
    };
    if (settingsNavigation.current)
      settingsNavigation.current.requestExit(() => {
        setSettings(null);
        navigate();
      });
    else navigate();
  };
  useDeepLinks(openDeepLink, !busy, busy || Boolean(setup.dialog));
  const selectedKind = selected?.kind;
  useEffect(() => {
    if (selectedKind) setTab(selectedKind);
  }, [selectedKind]);
  useEffect(() => {
    if (!error || !state.user || setup.dialog) return;
    notify({
      title: errorFeedback?.errorTitle ?? "Couldn’t complete this action",
      kind: "error",
      action: errorFeedback?.retry
        ? {
            label: "Try again",
            onClick: () => void act(errorFeedback.retry!, errorFeedback),
          }
        : { label: "View details", onClick: showSyncDetails },
    });
  }, [
    error,
    errorFeedback,
    state.user,
    setup.dialog,
    notify,
    act,
    showSyncDetails,
  ]);
  const attention = useMemo(
    () => projectAttention(state, project),
    [state, project],
  );
  const statusOf = useMemo(() => {
    const items = new Map(
      attention.items.map((item) => [item.resourceId ?? item.key, item]),
    );
    const uploads = new Map<string, Snapshot["outbox"]>();
    for (const upload of state.outbox)
      if (upload.project === project && upload.resourceId)
        uploads.set(upload.resourceId, [
          ...(uploads.get(upload.resourceId) ?? []),
          upload,
        ]);
    const files = new Map<string, string[]>();
    for (const binding of state.bindings) {
      const id = bindingResourceId(binding);
      if (id && bindingProjectId(binding) === project)
        files.set(id, binding.paths ?? []);
    }
    const cache = new WeakMap<ProjectResource, IndexStatus | null>();
    return (resource: ProjectResource) => {
      const id = resource.resourceId;
      if (!cache.has(resource))
        cache.set(
          resource,
          resource.kind === "skill"
            ? skillStatus({
                resource,
                conflicted: conflicted.has(id),
                attention: items.get(id),
                review: skillReviewState(resource, state, {
                  governed: selectedProject?.governed,
                }),
              })
            : listStatus({
                resource,
                conflicted: conflicted.has(id),
                attention: items.get(id),
                uploads: uploads.get(id) ?? [],
                governed: Boolean(selectedProject?.governed),
                files: files.get(id) ?? [],
              }),
        );
      return cache.get(resource) ?? null;
    };
  }, [attention, conflicted, state, project, selectedProject?.governed]);
  const updatesDialog =
    settings === "updates" && (!state.user || state.onboarding?.active) ? (
      <Modal
        onClose={() => setSettings(null)}
        title="Updates"
        className="settings-updates-dialog"
        size="wide"
        footer={
          <Button size="sm" onClick={() => setSettings(null)}>
            Done
          </Button>
        }
      >
        <div className="settings-panel" data-section="updates">
          <SettingsUpdates updates={updates} />
        </div>
      </Modal>
    ) : null;
  const connectorsDialog =
    settings === "connections" && (!state.user || state.onboarding?.active) ? (
      <Modal
        title={settingsSections.connections.label}
        onClose={() => setSettings(null)}
        className="settings-updates-dialog"
        size="wide"
        footer={
          <Button size="sm" onClick={() => setSettings(null)}>
            Done
          </Button>
        }
      >
        <div className="settings-panel" data-section="connections">
          <SettingsPluginConnections state={state} />
        </div>
      </Modal>
    ) : null;
  const connectorDialog = activeConnectorRequest && (
    <PluginAuthorization
      key={activeConnectorRequest.requestId}
      automatic
      request={activeConnectorRequest}
      scope={workspaceScope}
      onClose={closeConnectorRequest}
    />
  );
  if (!state.user)
    return (
      <>
        <SignIn
          account={account}
          run={run}
          error={error || refreshError}
          invite={
            setup.dialog === "join"
              ? { serviceUrl: setup.inviteService, onCancel: setup.close }
              : undefined
          }
        />
        {updatesDialog}
        {connectorsDialog}
        {connectorDialog}
        <ToastViewport />
      </>
    );
  if (state.onboarding?.active)
    return (
      <>
        <Onboarding
          key={`${state.profile}:${state.user}:${state.config?.apiUrl}`}
          state={state}
          refresh={refresh}
          onComplete={setProject}
          invite={
            setup.dialog === "join"
              ? { link: setup.input, onClose: setup.close }
              : undefined
          }
        />
        {updatesDialog}
        {connectorsDialog}
        {connectorDialog}
        <ToastViewport />
      </>
    );
  const openResource = (id: string) => {
    setResource(id);
    view.setChanges(false);
  };
  const openSyncReview = ({
    projectId,
    item,
  }: {
    projectId: string;
    item: AttentionItem;
  }) => {
    const targetProject = state.projects.find((p) => p.id === projectId);
    if (!targetProject) return;
    const target = catalogResources.find(
      (r) => r.resourceId === item.resourceId && r.projectId === projectId,
    );
    setProject(projectId);
    setInboxScope(null);
    setGovernance(null);
    if (
      target?.kind === "skill" &&
      skillReviewState(target, state, targetProject).incoming
    ) {
      setGovernance({ resource: target.resourceId, mode: "incoming" });
    }
    if (target && !target.deleted && (target.kind === "skill" || !item.draft)) {
      setTab(target.kind);
      openResource(target.resourceId);
    } else {
      openManagement("requests", "open", projectId);
    }
  };
  const runSyncAction = (action: SyncPanelAction) => {
    switch (action.kind) {
      case "syncNow":
        return act(() => invoke("sync_now"), {
          errorTitle: "Couldn’t request sync",
        });
      case "cancel":
        return act(
          async () => {
            await invoke("cancel_sync", { projectId: action.projectId });
            await refreshQueue();
          },
          { errorTitle: "Couldn’t cancel sync" },
        );
      case "turnOn":
        return act(
          async () => {
            await invoke("background_agent", { enabled: true });
            productAction()("settings_background_sync_changed", true);
            await invoke("sync_now");
          },
          { errorTitle: "Couldn’t turn on sync" },
        );
      case "signIn":
        return leaveSettings(() => {
          void act(
            async () => {
              await invoke("sign_out", { signInAgain: true });
              setResource("");
              setTab("home");
            },
            { errorTitle: "Couldn’t start sign-in" },
          );
        });
      case "copyPath":
        return act(() => navigator.clipboard.writeText(action.path), {
          successTitle: "Path copied",
          errorTitle: "Couldn’t copy path",
        });
      case "rescanProject":
        return act(
          () => invoke("rescan_project", { projectId: action.projectId }),
          { errorTitle: "Couldn’t retry scan" },
        );
      case "retryUploads":
        return act(
          () => invoke("retry_uploads", { projectId: action.projectId }),
          { errorTitle: "Couldn’t retry uploads" },
        );
      case "reconnect":
        return act(() =>
          connectProject(action.projectId, action.sourceId, action.path),
        );
      case "open":
        return leaveSettings(() => {
          setProject(action.projectId);
          setInboxScope(null);
          openResource(action.resourceId);
          const kind = state.resources.find(
            (r) =>
              r.resourceId === action.resourceId &&
              r.projectId === action.projectId,
          )?.kind;
          if (kind) setTab(kind);
        });
      case "review":
        return leaveSettings(() => openSyncReview(action));
      case "reviewUpload":
        return;
      case "requests":
        return leaveSettings(() => {
          setProject(action.projectId);
          openManagement("requests", "open", action.projectId);
        });
      case "dismissError":
        return setError("");
      case "refresh":
        return refresh().catch(() => {});
    }
  };
  const closeDetail = () => {
    setReturnFocus(resource);
    setResource("");
    view.setPreview("");
  };
  const governanceSkill = governance
    ? state.resources.find(
        (item) =>
          item.resourceId === governance.resource &&
          item.projectId === project &&
          item.kind === "skill",
      )
    : undefined;
  const trackScreen = !(
    state.onboarding?.active ||
    setup.dialog ||
    connectorDialog ||
    governance ||
    deleteTarget ||
    (repositorySetupProject && !alreadyConnectedRepositories)
  );
  const workspaceUsageScreen =
    settings === "members"
      ? "member_list_viewed"
      : settings || inboxOpen
        ? undefined
        : selectedProject
          ? undefined
          : "project_list_viewed";
  const projectUsagePage =
    tab === "home" || tab === "reviews" || tab === "members"
      ? tab
      : (selected?.kind ?? tab);
  const resourceLabel = pageLabels[tab];
  const collectionLabel =
    resourceLabel.charAt(0).toUpperCase() + resourceLabel.slice(1);
  const listPage = tab === "memory" || tab === "plan" || tab === "session";
  const repositoryProject = activeSources(selectedProject?.sources).some(
    (source) => source.repository,
  );
  const connect = {
    repositories: repositoryProject,
    busy,
    onConnect: () =>
      repositoryProject
        ? openSettings("general")
        : selectedProject
          ? setConnectDialog({
              projectId: project,
              projectName: projectLabel(selectedProject),
              scope: workspaceScope,
            })
          : undefined,
  };
  const accessRequest =
    selectedProject &&
    (tab === "memory" ||
      tab === "skill" ||
      tab === "plan" ||
      tab === "session") ? (
      <RequestAccess
        key={JSON.stringify([
          project,
          tab,
          selectedProject.governed,
          selectedProject.role,
        ])}
        project={selectedProject}
        kind={tab}
        state={state}
        onRefresh={refresh}
        className="resource-access-request"
      />
    ) : undefined;
  return (
    <ResourceMenuProvider
      key={workspaceScope}
      scope={projectScope}
      state={state}
      resources={catalogResources}
      busy={busy}
      act={act}
      onOpen={(item, compare) =>
        leaveSettings(() => {
          setInboxScope(null);
          setTab(item.kind);
          openResource(item.resourceId);
          setComparison(
            compare ? { resourceId: item.resourceId, target: compare } : null,
          );
        })
      }
      onReview={(item, mode) =>
        leaveSettings(() => setGovernance({ resource: item.resourceId, mode }))
      }
      onOpenRequests={(projectId, view) => {
        setProject(projectId);
        openManagement("requests", view, projectId);
      }}
      onOpenHandoffs={() => openSettings("handoffs")}
      onRefresh={async () => {
        const next = await workspace.refreshSnapshot();
        localCatalog.refresh();
        return next;
      }}
      onNotice={setNotice}
      onError={setError}
    >
      <div
        className="app"
        data-detail-kind={!settings ? selected?.kind : undefined}
      >
        <motion.aside
          initial={false}
          animate={{ width: sidebarCollapsed ? 88 : 240 }}
          transition={
            sidebarInstant || reducedMotion
              ? { duration: 0 }
              : sidebarCollapsed
                ? spring.slow.exit
                : spring.slow
          }
          className={`sidebar${sidebarCollapsed ? " sidebar-collapsed" : ""}`}
          data-motion={sidebarInstant ? "instant" : undefined}
        >
          <div
            className="sidebar-window-controls"
            data-tauri-drag-region
            aria-hidden="true"
          />
          <ProjectNavigation
            collapsed={sidebarCollapsed}
            projects={state.projects}
            projectId={project}
            activeKind={settings ? null : inboxOpen ? "inbox" : tab}
            resources={catalogResources}
            pendingCounts={localCatalog.pendingCounts}
            inbox={inboxAccount ? { openCount: openInboxCount } : undefined}
            reviewCount={
              !inactiveProject &&
              (selectedProject?.governed ||
                state.reviewRequests?.some(
                  (item) =>
                    item.projectId === project && isMemoryConflict(item),
                ))
                ? attention.items.reduce(
                    (count, item) => count + item.requests.length,
                    0,
                  )
                : undefined
            }
            onNavigate={(kind) =>
              leaveSettings(() => {
                if (kind === "inbox") {
                  if (!inboxOpen) refreshInbox();
                  setInboxScope(workspaceScope);
                  return;
                }
                setInboxScope(null);
                setTab(kind);
                setReview(null);
                setResource("");
                if (kind === "members") openManagement();
              })
            }
          />
          <div className="sidebar-footer">
            {updates.status?.update && (
              <SidebarUpdate
                key={updates.status.update.sha256}
                updates={updates}
                collapsed={sidebarCollapsed}
              />
            )}
            <SidebarQuickAccess
              settingsActive={Boolean(settings)}
              collapsed={sidebarCollapsed}
              onSettings={() => openSettings("account")}
              onCreate={() => leaveSettings(() => setup.show("create"))}
              onJoin={() => leaveSettings(() => setup.show("join"))}
            />
            <ProjectPicker
              projects={state.projects}
              projectId={project}
              collapsed={sidebarCollapsed}
              triggerRef={projectPickerTrigger}
              onEmptyAutoFocus={focusSettingsTrigger}
              projectActions={(target) => {
                const open: ItemMenuAction = {
                  id: "open",
                  label: "Open project",
                  icon: FolderOpenIcon,
                  onSelect: () =>
                    leaveSettings(() => {
                      setProject(target.id);
                      setInboxScope(null);
                      setResource("");
                      setTab("home");
                    }),
                };
                const settingsAction = (
                  id: string,
                  label: string,
                  section: SettingsSection,
                  icon: IconGlyph,
                ): ItemMenuAction => ({
                  id,
                  label,
                  icon,
                  restoreFocus: section !== "folder",
                  onSelect: () => openProjectSettings(target.id, section),
                });
                const actions: ItemMenuAction[] = [
                  open,
                  {
                    id: "link",
                    label: "Copy project link",
                    icon: LinkIcon,
                    onSelect: () =>
                      void act(
                        () =>
                          navigator.clipboard.writeText(
                            `orka://project/${target.id}`,
                          ),
                        {
                          successTitle: "Project link copied",
                          errorTitle: "Couldn’t copy project link",
                        },
                      ),
                  },
                  settingsAction(
                    "settings",
                    "Project settings…",
                    "general",
                    SettingsIcon,
                  ),
                  settingsAction(
                    "rename",
                    target.role === "owner"
                      ? "Rename project…"
                      : "Rename on this Mac…",
                    "general",
                    PencilIcon,
                  ),
                  settingsAction("members", "Members…", "members", UsersIcon),
                  settingsAction(
                    "folders",
                    "Source folders…",
                    "folder",
                    FolderIcon,
                  ),
                ];
                if (target.role === "owner" || target.role === "admin")
                  actions.push(
                    settingsAction(
                      "permissions",
                      "Permissions…",
                      "permissions",
                      ShieldUserIcon,
                    ),
                  );
                if (target.role === "owner")
                  actions.push(
                    {
                      id: "archive",
                      label: "Archive project",
                      icon: ArchiveIcon,
                      separator: true,
                      disabled: busy,
                      onSelect: () =>
                        requestProjectLifecycle(target.id, "archive"),
                    },
                    {
                      id: "delete",
                      label: "Delete project…",
                      icon: Trash2Icon,
                      danger: true,
                      disabled: busy,
                      restoreFocus: false,
                      onSelect: () =>
                        requestProjectLifecycle(target.id, "delete"),
                    },
                  );
                return actions;
              }}
              onProjectChange={(id) => {
                const change = () => {
                  setProject(id);
                  setResource("");
                  setReview(null);
                  setGovernance(null);
                };
                if (settings && settingsNavigation.current)
                  settingsNavigation.current.requestProject(id, change);
                else change();
              }}
            />
          </div>
        </motion.aside>
        <main
          data-inbox={
            (!settings && inboxOpen && Boolean(inboxAccount)) || undefined
          }
        >
          <WorkspaceHeader
            leading={
              review ? (
                <Button
                  size="sm"
                  variant="tertiary"
                  onClick={() => setReview(null)}
                >
                  <Icon icon={ArrowLeftIcon} /> Back to Reviews
                </Button>
              ) : !settings && !inboxOpen && inactiveProject ? (
                <Button
                  ref={(button) => {
                    if (
                      button &&
                      focusInactiveBack.current === inactiveProject.id
                    ) {
                      focusInactiveBack.current = null;
                      button.focus();
                    }
                  }}
                  size="sm"
                  variant="tertiary"
                  onClick={() => openSettings("projects")}
                >
                  <Icon icon={ArrowLeftIcon} /> Back to Projects
                </Button>
              ) : !settings && !inboxOpen && selected ? (
                <Button size="sm" variant="tertiary" onClick={closeDetail}>
                  <Icon icon={ArrowLeftIcon} /> Back to {collectionLabel}
                </Button>
              ) : undefined
            }
            title={
              settings
                ? "Settings"
                : inboxOpen
                  ? "Inbox"
                  : inactiveProject
                    ? projectLabel(inactiveProject)
                    : selectedProject
                      ? collectionLabel
                      : "Your projects"
            }
            collapsed={sidebarCollapsed}
            onToggle={(instant) => {
              setSidebarInstant(instant);
              setSidebarCollapsed((current) => !current);
            }}
            navigation={
              review && (
                <ReviewStepper
                  selection={review}
                  onChange={(selection) =>
                    setReview({ scope: projectScope, selection })
                  }
                />
              )
            }
            status={
              <>
                <SyncMenu
                  key={`${workspaceScope}:${syncDetailsRequest}`}
                  badge={
                    firstSync && tab === "home" && !settings && !inboxOpen
                      ? {
                          label:
                            firstSync === "syncing"
                              ? "Syncing"
                              : "Needs attention",
                          content: <SyncPill state={firstSync} quiet />,
                        }
                      : undefined
                  }
                  projectId={project}
                  triggerRef={syncStatusTrigger}
                  open={syncOpen}
                  onOpenChange={setSyncOpen}
                  revealActionError={
                    syncOpen && syncDetailsRequest > 0 && Boolean(error)
                  }
                  state={state}
                  queue={queue}
                  busy={busy}
                  actionError={
                    error
                      ? {
                          title:
                            errorFeedback?.errorTitle ??
                            "Couldn’t complete this action",
                          error,
                        }
                      : null
                  }
                  refreshError={refreshError}
                  onAction={runSyncAction}
                  onSettings={() => openSettings("sync")}
                  describeAttentionCount={!settings && inboxOpen}
                />
                {!settings && inboxOpen && inboxAccount && (
                  <div ref={setInboxHeaderActions} />
                )}
              </>
            }
          />
          <DesktopUsageScreen
            screen={trackScreen ? workspaceUsageScreen : undefined}
          />
          {settings ? (
            <SettingsModal
              ref={settingsNavigation}
              key={workspaceScope}
              state={state}
              updates={updates}
              initialProjectId={settingsProject ?? project}
              initialSection={settings}
              onSectionChange={setSettings}
              onViewInactiveProject={(id) => {
                setInboxScope(null);
                focusInactiveBack.current = id;
                setProject(id);
                setResource("");
                setReview(null);
                setGovernance(null);
                setTab("home");
                setSettings(null);
              }}
              onManage={(id, section) => {
                setProject(id);
                openManagement(section, "open", id);
              }}
              busy={busy}
              run={run}
              onSharingSaved={workspace.acknowledgeProjectSharing}
              onSyncActivity={(id) => {
                setInboxScope(null);
                setProject(id);
                setResource("");
                setTab("home");
                setSettings(null);
                showSyncDetails();
              }}
              onSignedOut={() => {
                setInboxScope(null);
                setSettings(null);
                setResource("");
                setTab("home");
              }}
              onClose={() => {
                setSettings(null);
                requestAnimationFrame(focusSettingsTrigger);
              }}
            />
          ) : inboxOpen && inboxAccount ? (
            <Inbox
              key={workspaceScope}
              account={inboxAccount}
              headerActions={inboxHeaderActions}
            />
          ) : inactiveProject ? (
            <InactiveProject
              key={inactiveProject.id}
              project={inactiveProject}
              busy={busy}
              run={(action, feedback) => run(action, true, feedback)}
            />
          ) : !selectedProject ? (
            <ProjectEmptyState
              onCreate={() => leaveSettings(() => setup.show("create"))}
              onJoin={() => leaveSettings(() => setup.show("join"))}
            />
          ) : (
            <>
              {!hasConnectedSource(selectedProject) &&
                selected?.kind !== "skill" &&
                !(listPage && !selected) && (
                  <FolderConnectionPrompt
                    projectName={projectLabel(selectedProject)}
                    platform={state.platform}
                    busy={busy}
                    repositories={connect.repositories}
                    onConnect={connect.onConnect}
                  />
                )}
              <Suspense
                fallback={
                  <p className="content-message" role="status">
                    Loading…
                  </p>
                }
              >
                <DesktopUsageScreen
                  localKey={selected?.resourceId ?? project}
                  screen={
                    trackScreen
                      ? selected &&
                        ["session", "memory", "skill", "plan"].includes(tab)
                        ? `resource_detail_viewed:${selected.kind}`
                        : projectUsageScreens[projectUsagePage]
                      : undefined
                  }
                />
                {tab === "reviews" ? (
                  <ReviewsPage
                    key={projectScope}
                    project={selectedProject}
                    scope={projectScope}
                    state={state}
                    review={review}
                    onReview={(selection) =>
                      setReview(selection && { scope: projectScope, selection })
                    }
                    destination={
                      reviewsDestination?.scope === projectScope
                        ? reviewsDestination
                        : undefined
                    }
                    onDestinationShown={consumeReviewsDestination}
                    onRefresh={refresh}
                    onReviewFile={(resource) => setGovernance({ resource })}
                  />
                ) : tab === "members" ? (
                  <MembersPage
                    key={project}
                    project={selectedProject}
                    state={state}
                    section="logs"
                    onSection={openManagement}
                    onRefresh={refresh}
                  />
                ) : tab === "home" ? (
                  <HomeSetup
                    key={projectScope}
                    state={state}
                    project={selectedProject}
                    resources={catalogResources}
                    refresh={refresh}
                    actions={{
                      settings: openSettings,
                      projectSettings: (section) =>
                        openProjectSettings(selectedProject.id, section),
                      repository: () => setRepositorySetup(selectedProject.id),
                      sessions: () => {
                        setTab("session");
                        setResource("");
                      },
                      open: (item) => {
                        setTab(item.kind);
                        openResource(item.resourceId);
                      },
                    }}
                  >
                    {({ checklist, toast }) => (
                      <ProjectHome
                        scope={workspaceScope}
                        titleCache={titleCache}
                        project={selectedProject}
                        user={state.user}
                        resources={catalogResources}
                        pendingCounts={localCatalog.pendingCounts}
                        checklist={checklist}
                        overlay={toast}
                        onNavigate={(kind) => {
                          setTab(kind);
                          setResource("");
                        }}
                        onOpen={(item) => {
                          setTab(item.kind);
                          openResource(item.resourceId);
                        }}
                      />
                    )}
                  </HomeSetup>
                ) : selected ? (
                  <ResourceDetail
                    key={`${workspaceScope}:${selected.resourceId}`}
                    scope={workspaceScope}
                    accessRequest={accessRequest}
                    resource={selected}
                    displayTitle={displayTitle(selected)}
                    project={selectedProject}
                    user={state.user}
                    deviceId={state.deviceId}
                    busy={busy}
                    conflicts={attention.items.flatMap(
                      (item) => item.conflicts,
                    )}
                    view={view}
                    act={act}
                    state={state}
                    offline={state.sync ? !state.sync.online : false}
                    onRefresh={refresh}
                    onGovernance={() =>
                      selected.local
                        ? openManagement("requests")
                        : setGovernance({ resource: selected.resourceId })
                    }
                    onNotice={setNotice}
                    onError={setError}
                  />
                ) : (
                  <ResourceIndex
                    key={`${workspaceScope}:${project}:${tab}`}
                    floatingAction={
                      tab === "skill" ? (
                        <GlobalSkillImport
                          key={`${workspaceScope}:${project}`}
                          project={selectedProject}
                          busy={busy}
                          run={run}
                          onReview={() => openManagement("requests")}
                        />
                      ) : undefined
                    }
                    accessRequest={accessRequest}
                    skillSummaries={skillSummaries}
                    kind={tab}
                    resources={resources}
                    filters={filters}
                    onFilters={(next) => index.set(tab, next)}
                    user={state.user}
                    displayTitle={displayTitle}
                    statusOf={statusOf}
                    repositories={repositories}
                    multiMember={
                      (state.governance?.find(
                        (item) => item.projectId === project,
                      )?.catalog.members?.length ?? 0) > 1
                    }
                    connected={hasConnectedSource(selectedProject)}
                    connect={connect}
                    noAccess={Boolean(
                      selectedProject.governed &&
                      selectedProject.role !== "owner" &&
                      state.governance?.find(
                        (item) => item.projectId === project,
                      )?.catalog.access[tab]?.mode === "hidden",
                    )}
                    loading={sessionTitles.loading}
                    discovering={localCatalog.loading}
                    discoveryResult={localCatalog.result}
                    onRefreshLocal={localCatalog.refresh}
                    status={
                      sessionTitles.unavailable && !sessionTitles.loading ? (
                        <div className="session-preview-status" role="status">
                          <span>Some session titles are unavailable.</span>
                          <Button
                            size="sm"
                            variant="tertiary"
                            onClick={sessionTitles.retry}
                          >
                            Retry
                          </Button>
                        </div>
                      ) : null
                    }
                    focusResource={returnFocus}
                    onFocusHandled={clearReturnFocus}
                    onOpen={openResource}
                  />
                )}
              </Suspense>
            </>
          )}
          <ToastViewport />
          {deleteTarget && (
            <SettingsDanger
              key={deleteTarget.id}
              project={deleteTarget}
              serviceUrl={state.config?.apiUrl}
              members={
                state.governance?.find(
                  (entry) => entry.projectId === deleteTarget.id,
                )?.catalog.members?.length ?? null
              }
              busy={busy}
              run={run}
              onComplete={() => setNotice("Project deleted")}
              standaloneDelete={{
                onClose: () => setProjectLifecycle(null),
                onCloseAutoFocus: (event) => {
                  event.preventDefault();
                  projectPickerTrigger.current?.focus();
                },
              }}
            />
          )}
        </main>
        {repositorySetupProject && !alreadyConnectedRepositories && (
          <RepositoryConnections
            key={`${workspaceScope}:${repositorySetup}`}
            project={repositorySetupProject}
            state={state}
            refresh={refresh}
            initiallyOpen
            dialogOnly
            initialSource={
              unconnectedRepositories.length === 1
                ? unconnectedRepositories[0]
                : undefined
            }
            onClose={() => setRepositorySetup("")}
            onConnecting={() => openSettings("general")}
          />
        )}
        {setup.dialog && (
          <ProjectSetupDialog
            key={`project-setup:${workspaceScope}`}
            mode={setup.dialog}
            repositoryEnabled={setup.repositoryEnabled}
            sourceMode={setup.sourceMode}
            onSourceMode={setup.setSourceMode}
            value={setup.input}
            selection={setup.selection}
            run={(action) => void act(action)}
            sharing={setup.sharing}
            onSharingChange={setup.setSharing}
            invite={setup.invite}
            busy={busy}
            waiting={setup.waiting}
            cancelling={setup.cancelling}
            onCancelWait={setup.cancelWait}
            connectingFolders={setup.connectingFolders}
            folderError={setup.folderError}
            error={error}
            onChange={setup.setInput}
            onClose={setup.close}
            onSubmit={() => void act(setup.submit)}
            inviteService={setup.inviteService}
            serviceMismatch={setup.serviceMismatch}
            onSwitchService={() =>
              void act(() => account.switchService(setup.inviteService))
            }
          />
        )}
        {governance !== null && selectedProject && governanceSkill && (
          <SkillReviewOverlay
            key={`${project}:${governanceSkill.resourceId}`}
            mode={governance.mode ?? "incoming"}
            project={selectedProject}
            resource={governanceSkill}
            state={state}
            onClose={() => setGovernance(null)}
            onRefresh={refresh}
            onNotice={setNotice}
          />
        )}
        {governance !== null && selectedProject && !governanceSkill && (
          <GovernanceDialog
            key={project}
            project={selectedProject}
            state={state}
            initialResource={governance.resource}
            onClose={() => setGovernance(null)}
            onRefresh={refresh}
          />
        )}
        {activeConnectDialog && (
          <ConnectFolderDialog
            projectId={activeConnectDialog.projectId}
            projectName={activeConnectDialog.projectName}
            onClose={() => setConnectDialog(null)}
            onConnected={refresh}
            onConnectGitHub={
              setup.repositoryEnabled
                ? () => {
                    setConnectDialog(null);
                    openSettings("general");
                  }
                : undefined
            }
          />
        )}
        {connectorDialog}
        {state.sessionFilesNoticePending && state.config?.apiUrl && (
          <SessionFilesNotice
            key={workspaceScope}
            user={state.user}
            service={state.config.apiUrl}
          />
        )}
        {!state.sessionFilesNoticePending &&
          state.user &&
          state.config?.apiUrl && (
            <PrivateCaptureNotice
              key={workspaceScope}
              user={state.user}
              service={state.config.apiUrl}
              online={state.sync?.online}
            />
          )}
      </div>
    </ResourceMenuProvider>
  );
}
