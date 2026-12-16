import { productAction } from "../platform/desktop-usage.js";
import React, {
  useEffect,
  useId,
  useLayoutEffect,
  useRef,
  useState,
  type CSSProperties,
} from "react";
import {
  ArrowRightLeftIcon,
  ChevronDownIcon,
  DownloadIcon,
  CopyIcon,
  Share2Icon,
  SquareTerminalIcon,
} from "lucide-react";
import { invoke } from "../platform/product-command.js";
import type {
  Project,
  ProjectResource,
  SessionSnapshotSelection,
} from "../../types.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { IconButton } from "../ui/icon-button.js";
import { Modal } from "../ui/modal.js";
import { Textarea } from "../ui/textarea.js";
import { CopyLinkButton } from "../ui/copy-link-button.js";
import { ActionPopover } from "../library/resource-actions.js";
import { PermissionSelect } from "../access/permission-select.js";
import {
  sessionTool,
  type ResourceActionHandlers,
  type SessionLaunchOption,
  type SessionTool,
  type SessionDestination,
} from "../library/use-resource-actions.js";

function AppIcon({
  option,
  tool,
}: {
  option?: SessionLaunchOption;
  tool: SessionTool;
}) {
  const [failed, setFailed] = useState<string | null>(null);
  const icon = option?.icon;
  const localIcon = icon && icon !== failed ? icon : undefined;
  // Only Codex and Claude ship a source icon; terminal agents use the
  // terminal icon.
  if (
    !localIcon &&
    ((tool !== "codex" && tool !== "claude") ||
      (option && option.destination !== "desktop"))
  )
    return <Icon icon={SquareTerminalIcon} />;
  return (
    <span className="ui-icon" aria-hidden="true">
      <img
        className={`resume-source-icon${!localIcon && tool === "codex" ? " resume-source-icon--codex" : ""}`}
        src={localIcon ?? `${import.meta.env.BASE_URL}source-icons/${tool}.svg`}
        alt=""
        draggable={false}
        onError={localIcon ? () => setFailed(localIcon) : undefined}
      />
    </span>
  );
}

export function SessionLauncher({
  resource,
  project,
  scope,
  busy,
  actions,
  sessionSelection,
  onShareHandoff,
  onError,
}: {
  resource: ProjectResource;
  project: Project;
  scope: string;
  busy: boolean;
  actions: ResourceActionHandlers;
  sessionSelection?: SessionSnapshotSelection | null;
  onShareHandoff?: (returnFocus?: () => HTMLElement | null) => void;
  onError: (message: string) => void;
}) {
  const tool = sessionTool(resource.source);
  const key = JSON.stringify([
    scope,
    resource.resourceId,
    resource.revision,
    resource.hash,
    resource.localForkId,
    project.id,
    project.path,
    project.sources,
  ]);
  const [state, setState] = useState<{
    key: string;
    refresh: number;
    options?: SessionLaunchOption[];
    error?: string;
  } | null>(null);
  const [refresh, setRefresh] = useState(0);
  const [copyFailure, setCopyFailure] = useState<{
    key: string;
    message: string;
  } | null>(null);
  const [terminalChoice, setTerminalChoice] = useState<{
    key: string;
    destination: SessionDestination;
  } | null>(null);
  const menu = useRef<HTMLDivElement>(null);
  const triggerRef = useRef<HTMLButtonElement>(null);
  const retryRef = useRef<HTMLButtonElement>(null);
  const restoreMenuFocus = useRef(false);
  const hints = useId();
  const current = state?.key === key ? state : null;
  const checking = current?.refresh !== refresh;
  const options = current?.options ?? [];
  const defaultOption =
    options.find((option) => option.isDefault) ?? options[0];
  const hosts = options.filter(
    (option, index) =>
      option.destination !== "desktop" &&
      options.findIndex((other) => other.destination === option.destination) ===
        index,
  );
  const host =
    (terminalChoice?.key === key &&
    hosts.some((option) => option.destination === terminalChoice.destination)
      ? terminalChoice.destination
      : undefined) ??
    (defaultOption?.destination !== "desktop"
      ? defaultOption?.destination
      : undefined) ??
    hosts[0]?.destination;
  const primary =
    defaultOption?.destination === "desktop"
      ? defaultOption
      : options.find(
          (option) =>
            option.tool === defaultOption?.tool && option.destination === host,
        );
  const targetLabel = (option: SessionLaunchOption) =>
    option.destination === "desktop"
      ? option.label
      : option.tool === "pi"
        ? "Pi"
        : option.tool === "opencode"
          ? "OpenCode"
          : option.tool === "antigravity"
            ? "Antigravity"
            : option.tool === "claude"
              ? "Claude Code CLI"
              : "Codex CLI";
  const label = primary
    ? targetLabel(primary)
    : tool === "claude"
      ? "Claude Desktop"
      : tool === "codex"
        ? "Codex"
        : "source app";
  const visibleOptions = options
    .filter(
      (option) =>
        option.destination === "desktop" || option.destination === host,
    )
    .sort((a, b) => Number(b === primary) - Number(a === primary));
  const forkOptions = visibleOptions.filter(
    (option) => option.tool === tool && option.mode === "resume",
  );
  const actionLabel =
    tool === "antigravity"
      ? "Start in Antigravity"
      : resource.source === "pi" &&
          primary?.tool === "pi" &&
          primary?.mode !== "handoff"
        ? "Open in Pi"
        : primary?.mode === "handoff"
          ? primary.destination === "desktop"
            ? `Continue in ${label}…`
            : `Start in ${label}`
          : primary?.mode === "fork" ||
              (!primary && !resource.fork && !resource.localForkId)
            ? `Fork and open in ${label}`
            : `Open in ${label}`;
  useEffect(() => {
    if (!tool) return;
    let cancelled = false;
    void invoke<SessionLaunchOption[]>("session_launch_options", {
      id: resource.resourceId,
    }).then(
      (options) => {
        if (!cancelled) {
          restoreMenuFocus.current =
            Array.isArray(options) &&
            document.activeElement === retryRef.current;
          setState(
            Array.isArray(options)
              ? { key, refresh, options }
              : { key, refresh, error: "Invalid launch options" },
          );
        }
      },
      (error) => {
        if (!cancelled) setState({ key, refresh, error: String(error) });
      },
    );
    return () => {
      cancelled = true;
    };
  }, [key, resource.resourceId, refresh, tool]);

  useLayoutEffect(() => {
    if (!restoreMenuFocus.current) return;
    restoreMenuFocus.current = false;
    const target = menu.current?.querySelector<HTMLButtonElement>(
      '[role="menuitem"]:not(:disabled)',
    );
    (target ?? triggerRef.current)?.focus();
  }, [state]);

  const antigravityHint = (destination: SessionDestination) =>
    destination === "iterm2"
      ? "Review the start command in iTerm2"
      : "Requests a new Antigravity conversation with this session’s context";
  const hintId = (name: string) => `${hints}-${name}`;
  const renderOption = (option: SessionLaunchOption) => {
    // Antigravity continues its own conversations as new ones too.
    const handoff = option.mode === "handoff";
    const name = `${option.tool}:${option.destination}`;
    const hint =
      option.reason ??
      (option.tool === "antigravity"
        ? antigravityHint(option.destination)
        : handoff
          ? option.destination === "desktop"
            ? "Starts a new conversation with this session’s context"
            : `Starts a new conversation in ${option.label} with this session’s context`
          : option.destination !== "desktop"
            ? `${option.mode === "fork" ? "New fork" : "Existing session"} in ${option.label}`
            : undefined);
    return (
      <React.Fragment key={name}>
        <Button
          variant="tertiary"
          size="sm"
          role="menuitem"
          disabled={busy || !option.available}
          title={hint}
          aria-describedby={hint ? hintId(name) : undefined}
          onClick={() => void actions.resume(option)}
        >
          <AppIcon option={option} tool={option.tool} />
          <span className="session-launcher-option-text">
            {option.tool === "antigravity" && tool === "antigravity"
              ? "Start in Antigravity"
              : handoff
                ? `Continue in ${targetLabel(option)}…`
                : option.mode === "fork"
                  ? `Fork in ${targetLabel(option)}`
                  : `Open in ${targetLabel(option)}`}
          </span>
          {option === primary && option.available && (
            <span className="session-launcher-default">Default</span>
          )}
        </Button>
        {hint && (
          <span id={hintId(name)} hidden>
            {hint}
          </span>
        )}
      </React.Fragment>
    );
  };
  // Sessions from agents Orka cannot open yet stay readable and shareable.
  if (!tool) return null;
  const toolDisplayName: Record<SessionTool, string> = {
    claude: "Claude",
    codex: "Codex",
    pi: "Pi",
    opencode: "OpenCode",
    antigravity: "Antigravity",
  };
  return (
    <div className="session-launcher">
      {actions.pendingHandoff && (
        <div
          className="session-launcher-handoff-pending"
          role="status"
          aria-live="polite"
        >
          <span className="session-launcher-handoff-label">
            <Icon icon={ArrowRightLeftIcon} />
            <span>Context handoff pending</span>
          </span>
          <span className="session-launcher-handoff-route">
            {toolDisplayName[actions.pendingHandoff.from]} →{" "}
            {toolDisplayName[actions.pendingHandoff.to]}
          </span>
        </div>
      )}
      <div className="session-launcher-controls">
        <Button
          variant="primary"
          size="sm"
          className="session-launcher-open"
          aria-label={actionLabel}
          title={
            primary?.reason ??
            (current?.error
              ? "Open the menu to retry checking apps"
              : primary
                ? primary.tool === "antigravity"
                  ? antigravityHint(primary.destination)
                  : primary.mode === "handoff" &&
                      primary.destination !== "desktop"
                    ? `Starts a new conversation immediately in ${label}`
                    : actionLabel
                : current
                  ? "No compatible app available"
                  : "Checking apps…")
          }
          disabled={busy || !tool || !primary?.available}
          onClick={() => primary && void actions.resume(primary)}
        >
          {tool && <AppIcon option={primary} tool={primary?.tool ?? tool} />}{" "}
          {actionLabel}
        </Button>
        <ActionPopover
          label="Open session"
          className="session-launcher-popover"
          onOpenChange={(open) => {
            if (open) productAction()("session_launcher_opened");
            if (open && current && !checking) setRefresh((value) => value + 1);
          }}
          trigger={
            <IconButton
              ref={triggerRef}
              icon={ChevronDownIcon}
              size="sm"
              variant="primary"
              className="session-launcher-trigger"
              aria-label="Choose how to open session"
              aria-haspopup="menu"
              disabled={busy}
            />
          }
        >
          <div
            ref={menu}
            role="menu"
            aria-label="Open session"
            onKeyDown={(event) => {
              const items = Array.from(
                menu.current?.querySelectorAll<HTMLButtonElement>(
                  '[role="menuitem"]:not(:disabled)',
                ) ?? [],
              );
              const index = items.indexOf(
                document.activeElement as HTMLButtonElement,
              );
              const next =
                event.key === "ArrowDown"
                  ? items[(index + 1) % items.length]
                  : event.key === "ArrowUp"
                    ? items[(index - 1 + items.length) % items.length]
                    : event.key === "Home"
                      ? items[0]
                      : event.key === "End"
                        ? items[items.length - 1]
                        : undefined;
              if (next) {
                event.preventDefault();
                next.focus();
              }
            }}
          >
            {!current ? (
              <div className="session-launcher-skeleton">
                <span className="sr-only" role="status">
                  Checking apps…
                </span>
                {[132, 156, 118].map((width) => (
                  <span
                    key={width}
                    aria-hidden="true"
                    style={
                      { "--skeleton-width": `${width}px` } as CSSProperties
                    }
                  />
                ))}
              </div>
            ) : current.error ? (
              <>
                <p
                  className="session-launcher-status"
                  role={checking ? "status" : "alert"}
                >
                  {checking
                    ? "Checking compatible apps…"
                    : "Couldn’t check compatible apps."}
                </p>
                <Button
                  ref={retryRef}
                  variant="tertiary"
                  size="sm"
                  role="menuitem"
                  aria-disabled={checking || undefined}
                  data-keep-open
                  onClick={() => {
                    if (!checking) setRefresh((value) => value + 1);
                  }}
                >
                  Retry checking apps
                </Button>
              </>
            ) : (
              <>
                {visibleOptions.map(renderOption)}
                {forkOptions.length > 0 && (
                  <div
                    role="separator"
                    className="session-launcher-separator"
                  />
                )}
                {forkOptions.map((forkOption) => {
                  const name = `fork:${forkOption.tool}:${forkOption.destination}`;
                  const hint =
                    forkOption.forkReason ??
                    (forkOption.destination === "desktop"
                      ? "Creates another session"
                      : `Creates another session in ${forkOption.label}`);
                  return (
                    <React.Fragment key={name}>
                      <Button
                        variant="tertiary"
                        size="sm"
                        role="menuitem"
                        disabled={
                          busy ||
                          !(forkOption.forkAvailable ?? forkOption.available)
                        }
                        title={hint}
                        aria-describedby={hintId(name)}
                        onClick={() => void actions.resume(forkOption, true)}
                      >
                        <AppIcon option={forkOption} tool={forkOption.tool} />
                        <span className="session-launcher-option-text">
                          Fork and open in {targetLabel(forkOption)}
                        </span>
                      </Button>
                      <span id={hintId(name)} hidden>
                        {hint}
                      </span>
                    </React.Fragment>
                  );
                })}
                {options.length === 0 && (
                  <p className="session-launcher-status">
                    No compatible app available.
                  </p>
                )}
              </>
            )}
            {!current?.error && (
              <div role="separator" className="session-launcher-separator" />
            )}
            {sessionSelection !== null && (
              <CopyLinkButton
                value={JSON.stringify([key, sessionSelection])}
                label="Copy session prompt"
                usageEvent="session_prompt_copied"
                errorTitle="Couldn’t copy session prompt"
                loadValue={actions.sessionPrompt}
                icon={CopyIcon}
                variant="tertiary"
                role="menuitem"
                disabled={busy}
                onError={(message) =>
                  setCopyFailure(message ? { key, message } : null)
                }
              />
            )}
            {sessionSelection !== null && (
              <Button
                variant="tertiary"
                size="sm"
                role="menuitem"
                disabled={busy}
                onClick={() => void actions.exportZip(sessionSelection)}
              >
                <Icon icon={DownloadIcon} /> Download session (.zip)…
              </Button>
            )}
            {onShareHandoff && (
              <Button
                variant="tertiary"
                size="sm"
                role="menuitem"
                disabled={busy}
                onClick={() => onShareHandoff(() => triggerRef.current)}
              >
                <Icon icon={Share2Icon} /> Share handoff link…
              </Button>
            )}
          </div>
          {copyFailure?.key === key && (
            <p
              role="alert"
              className="session-launcher-status session-launcher-copy-error"
            >
              {copyFailure.message}
            </p>
          )}
          {hosts.length > 1 && host && (
            <div className="session-launcher-host" data-keep-open>
              <span>Terminal</span>
              <PermissionSelect
                label="Terminal application"
                value={host}
                disabled={busy}
                options={hosts.map((option) => ({
                  value: option.destination,
                  label: option.label,
                }))}
                onChange={(destination) => {
                  setTerminalChoice({ key, destination });
                  // The saved terminal becomes the default for every session.
                  void invoke("set_session_terminal", { destination }).catch(
                    (error: unknown) => onError(String(error)),
                  );
                }}
              />
            </div>
          )}
        </ActionPopover>
      </div>
      {actions.manualCommand && (
        <Modal
          title={
            tool === "antigravity"
              ? `Start Antigravity in ${actions.manualDestination}`
              : `Continue in ${actions.manualDestination}`
          }
          size="wide"
          closeLabel={
            tool === "antigravity"
              ? "Close start command"
              : "Close resume command"
          }
          onClose={actions.dismissManualCommand}
          dismissOnBackdrop
          footer={
            <>
              <Button onClick={actions.dismissManualCommand}>Close</Button>
              <CopyLinkButton
                label="Copy command"
                usageEvent="session_command_copied"
                errorTitle="Couldn’t copy command"
                value={actions.manualCommand}
                onError={onError}
              />
            </>
          }
        >
          <p>
            {actions.manualDestination} hasn’t confirmed startup.{" "}
            {tool === "antigravity"
              ? "If Antigravity is still closed, copy and run this command to start a new conversation."
              : "If the session isn’t already open, copy this command and run it there to continue. A cross-app continuation starts a new conversation when the command runs."}
          </p>
          <Textarea
            label={tool === "antigravity" ? "Start command" : "Resume command"}
            readOnly
            value={actions.manualCommand}
            rows={5}
          />
        </Modal>
      )}
    </div>
  );
}
