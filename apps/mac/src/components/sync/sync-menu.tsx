import "./sync-menu.css";
import { ChevronRightIcon } from "@primer/octicons-react";
import * as Popover from "@radix-ui/react-popover";
import {
  CircleCheckIcon,
  CircleFadingArrowUpIcon,
  ClockIcon,
  CloudOffIcon,
  DownloadIcon,
  FolderIcon,
  InfoIcon,
  RefreshCwIcon,
  SettingsIcon,
  WifiOffIcon,
  XIcon,
} from "lucide-react";
import React, {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { Snapshot, SyncQueueEntry } from "../../types.js";
import { Button } from "../ui/button.js";
import { useProductView } from "../platform/desktop-usage.js";
import { IconButton } from "../ui/icon-button.js";
import { Icon } from "../ui/icon.js";
import type { IconGlyph } from "../ui/icons.js";
import { UpdatedTime } from "../ui/updated-time.js";
import { useMemberLabel } from "../access/member-names.js";
import { memberLabel } from "../access/project-permissions.js";
import { useQueuedUploadReview } from "../library/resource-menu.js";
import {
  SessionRecoveryCard,
  useSessionRecoveryReview,
  type RecoveryResult,
} from "./session-recovery-card.js";
import {
  indexSyncPanelAttention,
  leavesPanel,
  presentNow,
  resolveSyncPanel,
  type ChipIndicator,
  type PanelIcon,
  type PanelRow,
  type SyncPanelAction,
  type SyncTab,
} from "./sync-panel-model.js";
import { receiptTitles } from "./sync-receipts.js";

const glyphs: Record<Exclude<PanelIcon, "ring">, IconGlyph> = {
  upload: CircleFadingArrowUpIcon,
  download: DownloadIcon,
  sync: RefreshCwIcon,
  pending: CircleFadingArrowUpIcon,
  check: CircleCheckIcon,
  clock: ClockIcon,
  wifiOff: WifiOffIcon,
  info: InfoIcon,
  cloudOff: CloudOffIcon,
};

const tabNames: Record<SyncTab, string> = {
  needsYou: "Needs you",
  upNext: "Up next",
  recent: "Recent",
};
const expandedProjectLimit = 3;

const closeButton = "button[aria-label='Close sync status']";
const fallbackFocus = (from: string | undefined) =>
  from?.startsWith("queue:")
    ? [
        ".sync-next-cancel:not(:disabled)",
        ".sync-needs-project",
        ".sync-now-action:not(:disabled)",
        closeButton,
      ]
    : [
        ".sync-needs-project",
        ".sync-now-action:not(:disabled):not([data-cancel])",
        closeButton,
      ];

function PanelGlyph({ icon }: { icon: PanelIcon }) {
  return icon === "ring" ? (
    <span className="sync-ring" aria-hidden="true" />
  ) : (
    <Icon icon={glyphs[icon]} size="sm" />
  );
}

function ChipGlyph({ indicator }: { indicator: ChipIndicator }) {
  return (
    <span
      className="sync-status-indicator"
      data-tone={indicator.tone}
      aria-hidden="true"
    >
      {indicator.kind === "dot" ? (
        <span className="sync-status-dot" />
      ) : indicator.icon === "ring" ? null : (
        <Icon icon={glyphs[indicator.icon]} size="xs" />
      )}
    </span>
  );
}

export function SyncMenu({
  state,
  projectId,
  queue = [],
  busy,
  actionError = null,
  refreshError = "",
  triggerRef,
  describeAttentionCount = false,
  revealActionError = false,
  open: controlledOpen,
  onOpenChange,
  onAction,
  onSettings,
  badge,
}: {
  badge?: { label: string; content: React.ReactNode };
  state: Snapshot;
  projectId?: string;
  queue?: SyncQueueEntry[];
  busy: boolean;
  actionError?: { title: string; error: string } | null;
  refreshError?: string;
  triggerRef?: React.Ref<HTMLButtonElement>;
  describeAttentionCount?: boolean;
  revealActionError?: boolean;
  open?: boolean;
  onOpenChange?: (open: boolean) => void;
  onAction: (action: SyncPanelAction) => unknown;
  onSettings: () => void;
}) {
  const reviewUpload = useQueuedUploadReview();
  const recoveryReview = useSessionRecoveryReview(state);
  const [recoveryResult, setRecoveryResult] = useState<
    (RecoveryResult & { projectId: string }) | null
  >(null);
  const currentRecoveryResult =
    recoveryResult &&
    state.projects.some((project) => project.id === recoveryResult.projectId)
      ? recoveryResult
      : null;
  const selectedMemberName = useMemberLabel(state.user);
  const [localOpen, setLocalOpen] = useState(false);
  const open = controlledOpen ?? localOpen;
  const setOpen = onOpenChange ?? setLocalOpen;
  const [now, setNow] = useState(Date.now);
  const revealErrorOnOpen = useRef(revealActionError);
  const projectListId = useId();
  const [expandedProjects, setExpandedProjects] = useState(
    () => new Map<string, boolean>(),
  );
  useEffect(() => {
    if (!open) {
      setExpandedProjects((current) => (current.size ? new Map() : current));
      return;
    }
    setNow(Date.now());
    const timer = window.setInterval(() => setNow(Date.now()), 30_000);
    return () => window.clearInterval(timer);
  }, [open]);
  const {
    user,
    projects,
    resources,
    bindings,
    conflicts,
    outbox,
    errors,
    reviewRequests,
    drafts,
    receipts,
  } = state;
  const receiptTitle = useMemo(
    () =>
      receipts
        ? receiptTitles(receipts, { resources, outbox, drafts })
        : undefined,
    [receipts, resources, outbox, drafts],
  );
  const attention = useMemo(
    () =>
      indexSyncPanelAttention({
        user,
        projects,
        resources,
        bindings,
        conflicts,
        outbox,
        errors,
        reviewRequests,
        drafts,
      }),
    [
      user,
      projects,
      resources,
      bindings,
      conflicts,
      outbox,
      errors,
      reviewRequests,
      drafts,
    ],
  );
  const panel = useMemo(
    () =>
      resolveSyncPanel(
        {
          state,
          projectId,
          queue,
          now,
          actionError,
          refreshError,
          memberName: (id, projectId) => {
            const members = state.governance?.find(
              (entry) => entry.projectId === projectId,
            )?.catalog.members;
            return members
              ? memberLabel(id, state.user, members)
              : selectedMemberName(id);
          },
        },
        attention,
        receiptTitle,
      ),
    [
      state,
      attention,
      receiptTitle,
      projectId,
      queue,
      now,
      actionError,
      refreshError,
      selectedMemberName,
    ],
  );
  useLayoutEffect(() => {
    if (!open) return;
    setExpandedProjects((current) => {
      const defaults = panel.needsYou.flatMap(({ projectId, rows }) =>
        projectId !== null && !current.has(projectId)
          ? [[projectId, rows.length <= expandedProjectLimit] as const]
          : [],
      );
      return defaults.length ? new Map([...current, ...defaults]) : current;
    });
  }, [open, panel.needsYou]);
  const view = presentNow(panel.now, now);
  useProductView(
    open && panel.needsYouCount > 0 ? "sync_issue_viewed" : undefined,
  );

  const scrollOffsets = useRef<Partial<Record<SyncTab, number>>>({});
  const [shown, setShown] = useState<{ open: boolean; tab?: SyncTab }>({
    open: false,
  });
  const kept = shown.open ? shown.tab : undefined;
  const tab =
    kept && panel.tabs.includes(kept)
      ? kept
      : panel.tabs.includes(panel.defaultTab)
        ? panel.defaultTab
        : panel.tabs[0];
  if (open ? !shown.open || shown.tab !== tab : shown.open)
    setShown({ open, tab });
  const chooseTab = (next: SyncTab) => setShown({ open: true, tab: next });
  const changeOpen = (next: boolean) => {
    if (next) scrollOffsets.current = {};
    setOpen(next);
  };

  const trigger = useRef<HTMLButtonElement | null>(null);
  const leaving = useRef(false);
  const setTrigger = (element: HTMLButtonElement | null) => {
    trigger.current = element;
    if (typeof triggerRef === "function") triggerRef(element);
    else if (triggerRef) triggerRef.current = element;
  };
  const [pressed, setPressed] = useState<string | null>(null);
  const run = (key: string, action: SyncPanelAction) => {
    if (leavesPanel(action)) {
      leaving.current = true;
      trigger.current?.focus();
      setOpen(false);
    }
    if (action.kind === "reviewUpload" && reviewUpload) {
      reviewUpload(action.uploadId);
      return;
    }
    setPressed(key);
    void Promise.resolve(onAction(action)).finally(() =>
      setPressed((current) => (current === key ? null : current)),
    );
  };
  const working = (key: string) => busy && pressed === key;

  const content = useRef<HTMLDivElement>(null);
  const focusInside = useRef(false);
  const lastFocused = useRef<string | undefined>(undefined);
  const lastFocusedProject = useRef<string | undefined>(undefined);
  useLayoutEffect(() => {
    if (!open || busy || !focusInside.current) return;
    const root = content.current;
    const active = document.activeElement;
    const stranded =
      active instanceof HTMLButtonElement &&
      active.disabled &&
      Boolean(root?.contains(active));
    if (active !== document.body && !stranded) return;
    const controls = Array.from(
      root?.querySelectorAll<HTMLButtonElement>("[data-focus]") ?? [],
    );
    const same = controls.find(
      (control) =>
        control.dataset.focus === lastFocused.current && !control.disabled,
    );
    if (same) return same.focus();
    const project = controls.find(
      (control) => control.dataset.focus === lastFocusedProject.current,
    );
    if (project) return project.focus();
    for (const selector of fallbackFocus(lastFocused.current)) {
      const target = root?.querySelector<HTMLElement>(selector);
      if (target) return target.focus();
    }
  });

  const list = useRef<HTMLDivElement | null>(null);
  const [fade, setFade] = useState(false);
  const updateFade = useCallback(() => {
    const element = list.current;
    setFade(
      Boolean(element) &&
        element!.scrollTop + element!.clientHeight < element!.scrollHeight - 1,
    );
  }, []);
  useLayoutEffect(updateFade);
  const observeList = useCallback(
    (element: HTMLDivElement | null) => {
      list.current = element;
      if (!element || !tab) return;
      element.scrollTop = scrollOffsets.current[tab] ?? 0;
      const observer = new ResizeObserver(updateFade);
      observer.observe(element);
      return () => {
        scrollOffsets.current[tab] = element.scrollTop;
        observer.disconnect();
        list.current = null;
      };
    },
    [tab, updateFade],
  );

  const tabs = useRef<Partial<Record<SyncTab, HTMLButtonElement | null>>>({});
  const moveTab = (event: React.KeyboardEvent, current: SyncTab) => {
    const index = panel.tabs.indexOf(current);
    const next =
      event.key === "ArrowRight"
        ? panel.tabs[(index + 1) % panel.tabs.length]
        : event.key === "ArrowLeft"
          ? panel.tabs[(index - 1 + panel.tabs.length) % panel.tabs.length]
          : event.key === "Home"
            ? panel.tabs[0]
            : event.key === "End"
              ? panel.tabs[panel.tabs.length - 1]
              : undefined;
    if (!next) return;
    event.preventDefault();
    chooseTab(next);
    tabs.current[next]?.focus();
  };
  const counts: Record<SyncTab, number> = {
    needsYou: panel.needsYouCount,
    upNext: panel.upNext.length,
    recent: 0,
  };
  const actionRow = (row: PanelRow, reasonClassName?: string) => (
    <li key={row.key} className="sync-needs-row">
      <div className="sync-needs-copy">
        <strong title={row.heading}>{row.heading}</strong>
        <span title={row.reason} className={reasonClassName}>
          {row.reason}
          {row.decidedAt && (
            <>
              {" · "}
              <UpdatedTime
                value={row.decidedAt}
                now={new Date(now)}
                label="Decided"
              />
            </>
          )}
        </span>
      </div>
      {row.action && (
        <Button
          variant="secondary"
          size="sm"
          className="sync-row-action"
          data-focus={row.key}
          aria-label={
            working(row.key)
              ? undefined
              : (row.accessibleLabel ?? `${row.label} ${row.heading}`)
          }
          disabled={busy}
          onClick={() => run(row.key, row.action!)}
        >
          {working(row.key) ? "Working…" : row.label}
        </Button>
      )}
    </li>
  );

  const { chip } = panel;
  return (
    <Popover.Root open={open} onOpenChange={changeOpen}>
      <Popover.Trigger asChild>
        <button
          type="button"
          ref={setTrigger}
          className={badge ? "sync-status sync-status--badge" : "sync-status"}
          aria-label={badge?.label ?? chip.name}
          title={badge?.label ?? chip.name}
        >
          {badge ? (
            badge.content
          ) : (
            <>
              <ChipGlyph indicator={chip.indicator} />
              <span className="sync-status-label">{chip.label}</span>
              {chip.count > 0 && (
                <span className="sync-status-count" aria-hidden="true">
                  {chip.count > 99 ? "99+" : chip.count}
                  {describeAttentionCount && chip.label !== "Needs you" && (
                    <span className="sync-status-count-label">
                      {chip.count === 1
                        ? " needs attention"
                        : " need attention"}
                    </span>
                  )}
                </span>
              )}
            </>
          )}
        </button>
      </Popover.Trigger>
      <Popover.Portal>
        <Popover.Content
          ref={content}
          className="sync-menu"
          side="bottom"
          align="end"
          sideOffset={8}
          collisionPadding={12}
          aria-label="Sync status and notifications"
          onOpenAutoFocus={(event) => {
            if (!revealErrorOnOpen.current) return;
            revealErrorOnOpen.current = false;
            const action = content.current?.querySelector<HTMLButtonElement>(
              '[data-focus="action-error"]:not(:disabled)',
            );
            if (action) {
              event.preventDefault();
              action.focus();
            }
          }}
          onCloseAutoFocus={(event) => {
            if (leaving.current && document.activeElement !== document.body)
              event.preventDefault();
            leaving.current = false;
          }}
          onFocus={(event) => {
            focusInside.current = true;
            lastFocused.current = (event.target as HTMLElement).dataset.focus;
            lastFocusedProject.current = (event.target as HTMLElement)
              .closest<HTMLElement>(".sync-needs-group")
              ?.querySelector<HTMLButtonElement>(".sync-needs-project")
              ?.dataset.focus;
          }}
          onBlur={(event) => {
            if (event.relatedTarget)
              focusInside.current = event.currentTarget.contains(
                event.relatedTarget,
              );
          }}
        >
          <div className="sync-menu-heading">
            <h2>Sync</h2>
            <IconButton
              icon={SettingsIcon}
              size="sm"
              variant="tertiary"
              aria-label="Sync settings"
              onClick={() => {
                setOpen(false);
                onSettings();
              }}
            />
            <Popover.Close asChild>
              <IconButton
                icon={XIcon}
                size="sm"
                variant="tertiary"
                aria-label="Close sync status"
              />
            </Popover.Close>
          </div>
          <section className="sync-now" aria-label="Current sync">
            <div className="sync-now-row">
              <div className="sync-now-copy">
                <strong role="status">
                  <span className="sync-now-icon" data-tone={view.tone}>
                    <PanelGlyph icon={view.icon} />
                  </span>
                  <span>{view.heading}</span>
                </strong>
                {view.detail && (
                  <p
                    title={view.detail}
                    className={
                      panel.now.kind === "accountError"
                        ? "sync-account-error"
                        : undefined
                    }
                    tabIndex={panel.now.kind === "accountError" ? 0 : undefined}
                  >
                    {view.detail}
                  </p>
                )}
              </div>
              {view.action && (
                <Button
                  variant="secondary"
                  size="sm"
                  className="sync-now-action"
                  aria-label={
                    working("now") ? undefined : view.action.accessibleLabel
                  }
                  data-focus="now"
                  data-cancel={view.action.run?.kind === "cancel" || undefined}
                  disabled={busy || !view.action.run}
                  onClick={() => run("now", view.action!.run!)}
                >
                  {working("now") ? "Working…" : view.action.label}
                </Button>
              )}
            </div>
            {view.progress && (
              <div
                className="sync-now-track"
                role="progressbar"
                aria-label={view.progress.label}
                aria-valuemin={0}
                aria-valuemax={view.progress.total}
                aria-valuenow={view.progress.completed}
                aria-valuetext={`${view.progress.completed} of ${view.progress.total} complete`}
              >
                <span
                  style={{
                    width: `${(view.progress.completed / view.progress.total) * 100}%`,
                  }}
                />
              </div>
            )}
          </section>
          {panel.now.kind !== "signedOut" && currentRecoveryResult && (
            <section className="session-recovery-result" role="status">
              <h4>
                {currentRecoveryResult.queued}{" "}
                {currentRecoveryResult.queued === 1 ? "choice" : "choices"}{" "}
                queued for sync
              </h4>
              {currentRecoveryResult.failures.length > 0 && (
                <>
                  <p>
                    {currentRecoveryResult.failures.length} still need review.
                  </p>
                  <ul>
                    {currentRecoveryResult.failures.map((message, i) => (
                      <li key={i}>{message}</li>
                    ))}
                  </ul>
                </>
              )}
              <Button
                variant="tertiary"
                size="sm"
                onClick={() => setRecoveryResult(null)}
              >
                Dismiss
              </Button>
            </section>
          )}
          {tab && (
            <>
              <div className="sync-tabs" role="tablist" aria-label="Sync lists">
                {panel.tabs.map((name) => (
                  <button
                    key={name}
                    ref={(element) => {
                      tabs.current[name] = element;
                    }}
                    type="button"
                    role="tab"
                    id={`sync-tab-${name}`}
                    aria-selected={tab === name}
                    aria-controls="sync-tab-panel"
                    tabIndex={tab === name ? 0 : -1}
                    className="sync-tab"
                    onClick={() => chooseTab(name)}
                    onKeyDown={(event) => moveTab(event, name)}
                  >
                    {tabNames[name]}
                    {counts[name] > 0 && (
                      <span className="sync-tab-count">{counts[name]}</span>
                    )}
                  </button>
                ))}
              </div>
              <div
                key={tab}
                ref={observeList}
                id="sync-tab-panel"
                className="sync-list"
                role="tabpanel"
                aria-labelledby={`sync-tab-${tab}`}
                tabIndex={0}
                data-fade={fade || undefined}
                onScroll={updateFade}
              >
                {tab === "needsYou" ? (
                  panel.needsYou.length ? (
                    panel.needsYou.map((group) => {
                      const { projectId, label, rows } = group;
                      const projectKey =
                        projectId === null ? undefined : `project:${projectId}`;
                      const listId = projectKey
                        ? `${projectListId}-${projectId}`
                        : undefined;
                      const expanded =
                        projectId === null ||
                        (expandedProjects.get(projectId) ??
                          rows.length <= expandedProjectLimit);
                      const missingFolder =
                        !expanded && rows[0].kind === "folder";
                      const count = rows.length;
                      return (
                        <div
                          key={projectKey ?? "workspace"}
                          className="sync-needs-group"
                        >
                          {projectId !== null && (
                            <Button
                              variant="tertiary"
                              size="sm"
                              className="sync-needs-project"
                              aria-expanded={expanded}
                              aria-controls={listId}
                              data-focus={projectKey}
                              onClick={() =>
                                setExpandedProjects((current) =>
                                  new Map(current).set(projectId, !expanded),
                                )
                              }
                            >
                              <ChevronRightIcon size={12} aria-hidden="true" />
                              <span
                                className="sync-project-name"
                                title={label ?? undefined}
                              >
                                {label}
                              </span>
                              {missingFolder && (
                                <span className="sync-project-priority">
                                  Missing folder
                                </span>
                              )}
                              <span className="sync-tab-count">
                                {count}
                                <span className="sr-only">
                                  {count === 1
                                    ? " notification"
                                    : " notifications"}
                                </span>
                              </span>
                            </Button>
                          )}
                          <ul
                            id={listId}
                            className="sync-needs"
                            aria-label={label ?? undefined}
                            hidden={!expanded}
                          >
                            {expanded &&
                              rows.map((row) =>
                                row.kind === "sessionRecovery" ? (
                                  <li key={row.key}>
                                    <SessionRecoveryCard
                                      episode={row.episode}
                                      review={recoveryReview}
                                      busy={busy}
                                      sharing={
                                        state.projects.find(
                                          (project) =>
                                            project.id === row.projectId,
                                        )?.sharing?.session !== false
                                      }
                                      device={
                                        state.devices?.find(
                                          (device) =>
                                            device.id === row.episode.device,
                                        )?.name
                                      }
                                      onOpen={(resourceId) =>
                                        run(row.key, {
                                          kind: "open",
                                          projectId: row.projectId,
                                          resourceId,
                                        })
                                      }
                                      onFinish={(result) =>
                                        setRecoveryResult({
                                          ...result,
                                          projectId: row.projectId,
                                        })
                                      }
                                    />
                                  </li>
                                ) : (
                                  actionRow(
                                    row,
                                    row.kind === "actionError" ||
                                      row.kind === "refreshError"
                                      ? "sync-recovery-error"
                                      : undefined,
                                  )
                                ),
                              )}
                          </ul>
                        </div>
                      );
                    })
                  ) : (
                    <p className="sync-empty">
                      <Icon icon={CircleCheckIcon} size="md" />
                      Nothing needs you
                    </p>
                  )
                ) : tab === "recent" ? (
                  panel.recent?.length ? (
                    <ul
                      className="sync-needs sync-recent"
                      aria-label="Recent uploads"
                    >
                      {panel.recent.map((row) => actionRow(row))}
                    </ul>
                  ) : (
                    <p className="sync-empty">
                      <Icon icon={CircleFadingArrowUpIcon} size="md" />
                      No recent uploads
                    </p>
                  )
                ) : panel.upNext.length ? (
                  <ul className="sync-next" aria-label="Up next">
                    {panel.upNext.map((row) => (
                      <li key={row.key} className="sync-next-row">
                        <Icon icon={FolderIcon} size="md" />
                        {row.note ? (
                          <span className="sync-next-copy">
                            <span className="sync-next-name" title={row.name}>
                              {row.name}
                            </span>
                            <span className="sync-next-note">{row.note}</span>
                          </span>
                        ) : (
                          <span className="sync-next-name" title={row.name}>
                            {row.name}
                          </span>
                        )}
                        <span
                          className="sync-pill"
                          data-tone={row.tone}
                          title={row.title}
                        >
                          {row.pill}
                        </span>
                        {row.cancel && (
                          <IconButton
                            icon={XIcon}
                            size="sm"
                            variant="tertiary"
                            className="sync-next-cancel"
                            data-focus={row.key}
                            aria-label={`Cancel sync for ${row.name}`}
                            disabled={busy}
                            onClick={() =>
                              run(row.key, {
                                kind: "cancel",
                                projectId: row.cancel!,
                              })
                            }
                          />
                        )}
                      </li>
                    ))}
                  </ul>
                ) : (
                  <p className="sync-empty">
                    <Icon icon={ClockIcon} size="md" />
                    Nothing queued
                  </p>
                )}
              </div>
            </>
          )}
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}
