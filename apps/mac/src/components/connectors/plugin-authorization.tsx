import { useProductView } from "../platform/desktop-usage.js";
import { useCallback, useEffect, useState } from "react";
import { invoke } from "../platform/product-command.js";
import { ChevronDownIcon, XIcon } from "@primer/octicons-react";
import * as Popover from "@radix-ui/react-popover";
import { Button } from "../ui/button.js";
import { IconButton } from "../ui/icon-button.js";
import { Modal } from "../ui/modal.js";
import "./plugin-authorization.css";

export interface PluginAccount {
  id: string;
  email: string | null;
  displayName: string | null;
}

const scopeLabels: Record<string, string> = {
  "orka.read": "Read",
  "orka.write": "Write",
  "orka.manage": "Manage",
  "orka.open_session": "Open sessions",
  "orka.inbox": "Inbox",
  "orka.feedback": "Product feedback",
  "orka.handoffs.read": "Find browser handoffs",
  "orka.handoffs.create": "Publish browser handoffs",
};

const optInScopes = new Set(["orka.handoffs.read", "orka.handoffs.create"]);

export function connectionScopeLabel(scope: string) {
  return scopeLabels[scope] ?? scope;
}

interface Authorization {
  requestId: string;
  account: PluginAccount;
  serviceOrigin: string;
  client: { id: string; name: string };
  scopes: string[];
  permissionDescriptions: string[];
  expiresAt: string;
  verified?: boolean;
}

const clientMarks = new Map<string, { image: string; light?: string }>([
  ["Codex", { image: "codex.png" }],
  ["Claude Code", { image: "claude.png" }],
  ["Claude", { image: "claude.png" }],
  ["OpenCode", { image: "opencode-dark.svg", light: "opencode-light.svg" }],
  ["Antigravity", { image: "antigravity.svg" }],
]);

const consentArt = "/connector-consent/";
const accessList = new Intl.ListFormat("en", { type: "conjunction" });

function describeAccess(scopes: string[]) {
  const inbox = scopes.includes("orka.inbox");
  const write = scopes.includes("orka.write");
  const readable = [
    "project context",
    inbox && "Inbox messages",
    scopes.includes("orka.handoffs.read") && "browser handoff details",
  ].filter((item): item is string => Boolean(item));
  const actions = [
    write && "edit and share content",
    scopes.includes("orka.manage") && "manage permissions",
    scopes.includes("orka.open_session") && "open sessions",
    write && inbox && "send Inbox messages",
    scopes.includes("orka.feedback") &&
      "send product feedback to Thencee administrators when using Thencee Cloud",
    scopes.includes("orka.handoffs.create") && "publish browser handoff links",
  ].filter((action): action is string => Boolean(action));
  const summary = `Read ${accessList.format(readable)}.`;
  return actions.length
    ? `${summary} Can ${accessList.format(actions)}.`
    : summary;
}

function ConsentArtwork({ preview }: { preview: Authorization }) {
  const mark = preview.verified
    ? clientMarks.get(preview.client.name)
    : undefined;
  return (
    <div className="connector-consent-art" aria-hidden="true">
      <div className="connector-consent-marks">
        <picture className="connector-client-tile" data-generic={!mark}>
          {mark?.light && (
            <source
              media="(prefers-color-scheme: light)"
              srcSet={consentArt + mark.light}
            />
          )}
          <img src={consentArt + (mark?.image ?? "plug.png")} alt="" />
        </picture>
        <div className="connector-brand-tile">
          <img src={consentArt + "orka.png"} alt="" />
        </div>
      </div>
    </div>
  );
}

function ConsentPermissions({
  preview,
  scopes,
  setScopes,
  busy,
  boundary,
}: {
  preview: Authorization;
  scopes: string[];
  setScopes: (scopes: string[]) => void;
  busy: boolean;
  boundary: HTMLElement;
}) {
  return (
    <Popover.Root>
      <Popover.Trigger asChild>
        <Button className="connector-consent-trigger" disabled={busy}>
          Advanced permissions
          <ChevronDownIcon size={12} aria-hidden="true" />
        </Button>
      </Popover.Trigger>
      <Popover.Portal container={boundary}>
        <Popover.Content
          className="connector-consent-popover"
          aria-labelledby="connector-permissions-title"
          side="top"
          sideOffset={6}
          collisionBoundary={boundary}
          collisionPadding={8}
          avoidCollisions={false}
        >
          <div className="connector-consent-popover-header">
            <h3 id="connector-permissions-title">Advanced permissions</h3>
            <Popover.Close asChild>
              <IconButton
                icon={XIcon}
                size="sm"
                variant="tertiary"
                aria-label="Close permissions"
              />
            </Popover.Close>
          </div>
          <ul className="plugin-permissions" aria-label="Requested permissions">
            {preview.permissionDescriptions.map((description, index) => {
              const requested = preview.scopes[index];
              return (
                <li key={requested}>
                  <label className="connector-permission">
                    <input
                      type="checkbox"
                      checked={scopes.includes(requested)}
                      disabled={busy || requested === "orka.read"}
                      onChange={(event) =>
                        setScopes(
                          event.currentTarget.checked
                            ? [...scopes, requested]
                            : scopes.filter((scope) => scope !== requested),
                        )
                      }
                    />
                    <span>{description}</span>
                  </label>
                </li>
              );
            })}
          </ul>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

export function PluginAuthorization({
  request,
  scope,
  onClose,
  automatic = false,
}: {
  request: { requestId: string; scope: string };
  scope: string;
  onClose: () => void;
  automatic?: boolean;
}) {
  const [preview, setPreview] = useState<Authorization | null>(null);
  const [error, setError] = useState("");
  const [busy, setBusy] = useState(false);
  const [approved, setApproved] = useState(false);
  const [selectedScopes, setSelectedScopes] = useState<string[] | null>(null);
  const [attempt, setAttempt] = useState(0);
  const [boundary, setBoundary] = useState<HTMLElement | null>(null);
  const contentRef = useCallback((node: HTMLDivElement | null) => {
    setBoundary(node?.closest<HTMLElement>(".plugin-authorization") ?? null);
  }, []);
  const focusDone = useCallback((button: HTMLButtonElement | null) => {
    button?.focus();
  }, []);
  const changed = request.scope !== scope;
  const scopes =
    preview?.scopes.filter(
      (item) => selectedScopes?.includes(item) ?? !optInScopes.has(item),
    ) ?? [];
  useEffect(() => {
    if (changed) {
      onClose();
      return;
    }
    let stopped = false;
    void invoke<Authorization | null>("plugin_authorization", {
      operation: "preview",
      input: {
        requestId: request.requestId,
        ...(automatic && { automatic: true }),
      },
    }).then(
      (result) => {
        if (stopped) return;
        if (!result) {
          onClose();
          return;
        }
        setPreview(result);
      },
      (failure: unknown) => {
        if (!stopped) setError(String(failure));
      },
    );
    return () => {
      stopped = true;
    };
  }, [request.requestId, changed, attempt, onClose, automatic]);
  useEffect(() => {
    if (!preview || approved) return;
    const remaining = Date.parse(preview.expiresAt) - Date.now();
    const timer = window.setTimeout(onClose, Math.max(0, remaining));
    return () => window.clearTimeout(timer);
  }, [preview, approved, onClose]);
  useEffect(() => {
    if (!automatic || changed || approved || busy) return;
    let stopped = false;
    let timer: number;
    const check = async () => {
      try {
        const pending = await invoke<{ requestId: string }[]>(
          "plugin_connection_requests",
        );
        if (
          !stopped &&
          !pending.some((item) => item.requestId === request.requestId)
        ) {
          onClose();
          return;
        }
      } catch {
        // A temporary native error can be checked again on the next poll.
      }
      if (!stopped) timer = window.setTimeout(() => void check(), 1000);
    };
    timer = window.setTimeout(() => void check(), 1000);
    return () => {
      stopped = true;
      window.clearTimeout(timer);
    };
  }, [automatic, request.requestId, changed, approved, busy, onClose]);
  const close = async () => {
    if (busy) return;
    setBusy(true);
    try {
      await invoke("plugin_authorization", {
        operation: "cancel",
        input: { requestId: request.requestId },
      });
    } catch {
      // Unapproved requests also expire in the native broker.
    }
    onClose();
  };
  const approve = async () => {
    if (!preview || busy || changed) return;
    setBusy(true);
    setError("");
    try {
      const result = await invoke<{ approved: boolean } | null>(
        "plugin_authorization",
        {
          operation: "approve",
          input: { requestId: preview.requestId, scopes },
        },
      );
      if (result?.approved) setApproved(true);
      else onClose();
    } catch (failure) {
      setError(String(failure));
    } finally {
      setBusy(false);
    }
  };
  useProductView(preview ? "connector_consent_viewed" : undefined);
  if (approved)
    return (
      <Modal
        title="Connection approved"
        size="compact"
        onClose={onClose}
        className="plugin-authorization"
        closeLabel="Close connection"
        footer={
          <Button variant="primary" ref={focusDone} onClick={onClose}>
            Done
          </Button>
        }
      >
        <p role="status">Return to your assistant to use Thencee.</p>
      </Modal>
    );

  return (
    <Modal
      title="Connect to Thencee"
      onClose={() => void close()}
      className="plugin-authorization plugin-authorization--consent"
      closeLabel="Close connection"
      closeDisabled={busy}
      footer={
        <>
          <Button disabled={busy} onClick={() => void close()}>
            Cancel
          </Button>
          {error && !changed && (
            <Button
              disabled={busy}
              onClick={() => {
                setError("");
                setPreview(null);
                setAttempt((value) => value + 1);
              }}
            >
              Retry connection
            </Button>
          )}
          <Button
            variant="primary"
            disabled={!preview || busy || changed || Boolean(error)}
            onClick={() => void approve()}
          >
            {busy ? "Connecting…" : "Allow connection"}
          </Button>
        </>
      }
    >
      {error && (
        <p role="alert" className="connector-feedback" tabIndex={0}>
          {error}
        </p>
      )}
      <div
        ref={contentRef}
        className="plugin-authorization-content"
        aria-busy={busy}
        role="region"
        aria-label="Connection details"
        tabIndex={0}
      >
        {!preview && !error && (
          <p role="status">Checking connection request…</p>
        )}
        {preview && (
          <>
            <ConsentArtwork preview={preview} />
            <div className="connector-consent-details">
              <h3>Connect {preview.client.name}</h3>
              <p className="connector-consent-summary" aria-live="polite">
                {describeAccess(scopes)}
              </p>
              <dl
                className="connector-consent-account"
                aria-label="Account and service on this Mac"
              >
                <div>
                  <dt className="sr-only">Account</dt>
                  <dd>
                    {preview.account.displayName ||
                      preview.account.email ||
                      preview.account.id}
                    {preview.account.email && preview.account.displayName && (
                      <span>{preview.account.email}</span>
                    )}
                  </dd>
                </div>
                <div>
                  <dt className="sr-only">Service</dt>
                  <dd>{preview.serviceOrigin}</dd>
                </div>
              </dl>
              {boundary && (
                <ConsentPermissions
                  preview={preview}
                  scopes={scopes}
                  setScopes={setSelectedScopes}
                  busy={busy}
                  boundary={boundary}
                />
              )}
              <p className="connector-consent-note">
                {preview.verified
                  ? "Thencee verified this app and remembers your access on this Mac. Changing accounts or services requires approval again."
                  : "This app provided its name. Access ends when it quits."}
              </p>
            </div>
          </>
        )}
      </div>
    </Modal>
  );
}
