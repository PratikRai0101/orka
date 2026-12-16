import {
  Fragment,
  useEffect,
  useRef,
  useSyncExternalStore,
  type ReactNode,
} from "react";
import { Skeleton } from "skullet/react";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { productAction } from "../platform/desktop-usage.js";
import { invoke } from "../platform/product-command.js";

const hostNames = {
  codex: "Codex",
  claude: "Claude Code",
  opencode: "OpenCode",
  pi: "Pi",
  antigravity: "Antigravity",
} as const;

export type PluginHost = keyof typeof hostNames;

type Transport = "hosted" | "local";

const hostedSignIn: Record<PluginHost, ReactNode> = {
  codex: (
    <>
      Sign in with <code>codex mcp login orka</code>
    </>
  ),
  claude: (
    <>
      Sign in with <code>/mcp</code>
    </>
  ),
  opencode: (
    <>
      Sign in with <code>opencode mcp auth orka</code>
    </>
  ),
  pi: (
    <>
      Sign in with <code>pi mcp login orka</code>
    </>
  ),
  antigravity: "Sign in from MCP Servers → Authenticate",
};

const signOutNotices: Record<PluginHost, ReactNode> = {
  codex: (
    <>
      Couldn’t sign Codex out of Thencee. Sign out with{" "}
      <code>codex mcp logout orka</code>.
    </>
  ),
  claude: (
    <>
      Couldn’t sign Claude Code out of Thencee. Sign out with{" "}
      <code>claude mcp logout plugin:orka:orka</code>.
    </>
  ),
  opencode: (
    <>
      Couldn’t sign OpenCode out of Thencee. Sign out with{" "}
      <code>opencode mcp logout orka</code>.
    </>
  ),
  pi: (
    <>
      Couldn’t sign Pi out of Thencee. Sign out with{" "}
      <code>pi mcp logout orka</code>.
    </>
  ),
  antigravity:
    "Sign out of Thencee in Antigravity from MCP Servers → Sign Out.",
};

interface PluginHostUpdate {
  host: PluginHost;
  status:
    | "not_installed"
    | "update_available"
    | "up_to_date"
    | "managed_elsewhere"
    | "disabled"
    | "not_found"
    | "unavailable"
    | "updated"
    | "error"
    | "installed"
    | "install_error"
    | "marketplace_conflict"
    | "app_location_required"
    | "default_profile_required"
    | "host_update_required"
    | "package_update_required"
    | "newer_package";
  installedVersion: string | null;
  transport?: Transport;
  transportChanged?: boolean;
  switchHeld?: boolean;
  message?: string;
  kept?: string[];
  removable?: boolean;
  connectorRemoved?: boolean;
}

export interface PluginUpdateStatus {
  bundledVersion: string;
  hosts: PluginHostUpdate[];
  signOuts?: PluginHost[];
}

const moveOrka = "Move Thencee to Applications and reopen it";

const statusLabels: Record<PluginHostUpdate["status"], string> = {
  not_installed: "Not installed",
  update_available: "Update available",
  up_to_date: "Up to date",
  managed_elsewhere: "Update from its original marketplace",
  disabled: "Enable the plugin in Codex to update it here",
  not_found: "Not found on this Mac",
  unavailable: "Plugin controls unavailable",
  updated: "Updated",
  error: "Couldn’t update",
  installed: "Installed",
  install_error: "Couldn’t install",
  marketplace_conflict: "The local Thencee marketplace name is already in use",
  app_location_required: `${moveOrka} to install`,
  default_profile_required: "Open the default Thencee profile to install",
  host_update_required: "Update the command-line tools to install",
  package_update_required: "Update the local plugin package to install",
  newer_package: "Update Thencee to use the newer local plugin package",
};

const currentPluginStatuses = new Set<PluginHostUpdate["status"]>([
  "up_to_date",
  "updated",
  "installed",
]);

const transportNames: Record<Transport, string> = {
  hosted: "Hosted MCP",
  local: "the local connector",
};

function statusLabel({
  status,
  installedVersion,
  transport,
  switchHeld,
}: Pick<
  PluginHostUpdate,
  "status" | "installedVersion" | "transport" | "switchHeld"
>) {
  if (status !== "app_location_required" || !installedVersion)
    return statusLabels[status];
  if (!transport) return moveOrka;
  return switchHeld
    ? `${moveOrka} to switch to ${transportNames[transport]}`
    : `${moveOrka} to update`;
}

const sampleReport: PluginUpdateStatus = {
  bundledVersion: "0.0.0",
  hosts: [
    { host: "codex", status: "up_to_date", installedVersion: "0.0.0" },
    { host: "claude", status: "up_to_date", installedVersion: "0.0.0" },
    { host: "opencode", status: "up_to_date", installedVersion: "0.0.0" },
    { host: "pi", status: "up_to_date", installedVersion: "0.0.0" },
    { host: "antigravity", status: "up_to_date", installedVersion: "0.0.0" },
  ],
};

const unavailableReport: PluginUpdateStatus = {
  bundledVersion: "",
  hosts: sampleReport.hosts.map(({ host }) => ({
    host,
    status: "unavailable",
    installedVersion: null,
  })),
};

type Action = "check" | "update" | "remove";
type Status = PluginHostUpdate["status"];

const updatable: ReadonlySet<Status> = new Set([
  "update_available",
  "package_update_required",
  "error",
]);

const finished = (status: Status | undefined) =>
  status === "installed" || status === "updated" || status === "up_to_date"
    ? "done"
    : status === undefined ||
        status === "install_error" ||
        status === "error" ||
        status === "update_available"
      ? "failed"
      : "blocked";

interface PluginState {
  report: PluginUpdateStatus | null;
  reportService?: string;
  pending: Action | PluginHost | null;
  failed: Action | null;
  reason: string | null;
  removal: PluginHost | null;
  removed: boolean;
  signOutUnsaved?: PluginHost;
  signOutsRequested?: boolean;
}

// Native plugin operations outlive the Settings card that starts them.
let pluginState: PluginState = {
  report: null,
  pending: null,
  failed: null,
  reason: null,
  removal: null,
  removed: false,
};
const listeners = new Set<() => void>();
const getPluginState = () => pluginState;

function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => listeners.delete(listener);
}

function setPluginState(changes: Partial<PluginState>) {
  pluginState = { ...pluginState, ...changes };
  for (const listener of listeners) listener();
}

const listFormat = new Intl.ListFormat("en", { type: "conjunction" });

export const signOutNotice = (hosts: readonly PluginHost[]) =>
  `Sign ${listFormat.format(hosts.map((host) => hostNames[host]))} out of Thencee`;

export const revealSignOuts = () => setPluginState({ signOutsRequested: true });

function keptPaths(paths: readonly string[]) {
  const one = paths.length === 1;
  return `${listFormat.format(paths)}, which ${one ? "differs" : "differ"} from Thencee’s ${one ? "copy" : "copies"}`;
}

function PathText({ text }: { text: string }) {
  return Array.from(
    text.matchAll(/(?:~\/)?[^\s/]*\/|[^\s/]+|\s+/g),
    ({ 0: piece, index }) =>
      piece.endsWith("/") || text[index - 1] === "/" ? (
        <span key={index} className="connector-path-part">
          {piece}
        </span>
      ) : (
        piece
      ),
  );
}

function removedNote({
  host,
  kept = [],
  message,
  connectorRemoved,
}: PluginHostUpdate) {
  const except = kept.length ? `, except ${keptPaths(kept)}` : "";
  if (host === "opencode")
    return `Removed Thencee’s plugin and skills from OpenCode${except}. The orka connector stays in OpenCode’s configuration until you delete it there.`;
  const plugin = host === "pi" ? "extension" : "plugin";
  return `Removed Thencee’s ${connectorRemoved ? `${plugin}, skills and connector` : `${plugin} and skills`} from ${hostNames[host]}${except}.${message ? ` ${message}` : ""}`;
}

function switchNotice(hosts: readonly PluginHost[], transport: Transport) {
  const names = listFormat.format(hosts.map((host) => hostNames[host]));
  const one = hosts.length === 1;
  const connects = `${names} now ${one ? "connects" : "connect"}`;
  return transport === "hosted"
    ? `${connects} to Thencee directly. Sign in once from ${one ? names : "each"}. Choose the projects ${one ? "it" : "they"} can use. Actions that only work on this Mac stay in the Thencee app.`
    : `${connects} through the Thencee app on this Mac. Approve ${one ? "its request" : "each request"} here when ${one ? "it connects" : "they connect"}.`;
}

async function run(action: "check" | "update", service?: string) {
  if (pluginState.pending) return;
  const record = productAction();
  const updating =
    action === "update"
      ? (pluginState.report?.hosts ?? []).filter(({ status }) =>
          updatable.has(status),
        )
      : [];
  let settled: PluginHostUpdate[] = [];
  setPluginState({
    pending: action,
    failed: null,
    removed: false,
    signOutUnsaved: undefined,
  });
  try {
    const result = await invoke<PluginUpdateStatus>(
      action === "check" ? "plugin_update_status" : "update_orka_plugins",
    );
    const previous =
      pluginState.reportService === service ? pluginState.report : null;
    const hosts = result.hosts.map<PluginHostUpdate>((host) => {
      if (
        host.status === "unavailable" &&
        updating.some((entry) => entry.host === host.host)
      ) {
        return { ...host, status: "error" };
      }
      const old = previous?.hosts.find((entry) => entry.host === host.host);
      // Keep the reopen guidance while the native check confirms the same version.
      if (
        host.status === "up_to_date" &&
        (old?.status === "updated" || old?.status === "installed") &&
        old.installedVersion === host.installedVersion
      ) {
        return {
          ...old,
          transport: host.transport,
          transportChanged:
            old.transportChanged && old.transport === host.transport,
        };
      }
      if (host.status === "not_installed" && old?.status === "install_error") {
        return old;
      }
      return host;
    });
    settled = hosts;
    setPluginState({
      report: { ...result, hosts },
      reportService: service,
      pending: null,
    });
  } catch {
    setPluginState({ failed: action, pending: null });
  }
  for (const { host } of updating)
    record(
      "plugin_install_finished",
      host,
      "update",
      finished(settled.find((entry) => entry.host === host)?.status),
    );
}

async function install(host: PluginHost) {
  const { report, pending, failed } = pluginState;
  if (!report || pending || failed === "check") return;
  const record = productAction();
  setPluginState({ pending: host, removed: false });
  const result = await invoke<PluginHostUpdate>("install_orka_plugin", {
    host,
  }).catch((): PluginHostUpdate => ({
    host,
    status: "install_error",
    installedVersion: null,
  }));
  const outcome: PluginHostUpdate =
    result.status === "unavailable"
      ? { ...result, status: "install_error" }
      : result;
  record("plugin_install_finished", host, "install", finished(outcome.status));
  setPluginState({ report: withHost(host, outcome), pending: null });
}

async function remove(host: PluginHost) {
  const { report, pending, failed } = pluginState;
  if (!report || pending || failed === "check") return;
  const record = productAction();
  setPluginState({
    pending: "remove",
    failed: null,
    reason: null,
    removal: host,
    removed: false,
  });
  try {
    const result = await invoke<PluginHostUpdate>("remove_orka_plugin", {
      host,
    });
    record("plugin_install_finished", host, "remove", "done");
    setPluginState({
      report: withHost(result.host, result),
      pending: null,
      removed: true,
    });
  } catch (error) {
    record("plugin_install_finished", host, "remove", "failed");
    const latest = await invoke<PluginUpdateStatus>("plugin_update_status")
      .then(({ hosts }) => hosts.find((entry) => entry.host === host))
      .catch(() => undefined);
    setPluginState({
      report: withHost(host, latest),
      pending: null,
      failed: "remove",
      reason: typeof error === "string" ? error : null,
    });
  }
}

function withHost(host: PluginHost, update: PluginHostUpdate | undefined) {
  const { report } = pluginState;
  return (
    report && {
      ...report,
      hosts: report.hosts.map((entry) =>
        update && entry.host === host ? update : entry,
      ),
    }
  );
}

async function dismissSignOut(host: PluginHost) {
  try {
    await invoke("dismiss_assistant_sign_out", { host });
  } catch {
    setPluginState({ signOutUnsaved: host });
    return;
  }
  const { report, signOutUnsaved } = pluginState;
  setPluginState({
    report: report && {
      ...report,
      signOuts: report.signOuts?.filter((entry) => entry !== host),
    },
    signOutUnsaved: signOutUnsaved === host ? undefined : signOutUnsaved,
  });
}

export function SettingsPluginUpdates({ service }: { service?: string }) {
  const {
    report,
    reportService,
    pending,
    failed,
    reason,
    removal,
    removed,
    signOutUnsaved,
    signOutsRequested,
  } = useSyncExternalStore(subscribe, getPluginState);
  const modesKnown = reportService === service;
  const lastSignOut = useRef<HTMLDivElement>(null);

  useEffect(() => {
    void run("check", service);
  }, [service]);

  useEffect(() => () => setPluginState({ signOutsRequested: false }), []);

  useEffect(() => {
    if (!signOutsRequested || !report?.signOuts?.length) return;
    lastSignOut.current?.scrollIntoView({ block: "nearest" });
    setPluginState({ signOutsRequested: false });
  }, [signOutsRequested, report]);

  const hasUpdate = report?.hosts.some(
    ({ status }) =>
      status === "update_available" || status === "package_update_required",
  );
  const hasFailure = report?.hosts.some(({ status }) => status === "error");
  const reopen = report?.hosts
    .filter(({ host, status }) => status === "updated" && host !== "pi")
    .map(({ host }) => hostNames[host]);
  const installed = report?.hosts
    .filter(({ host, status }) => status === "installed" && host !== "pi")
    .map(({ host }) => hostNames[host]);
  const reloadPi = report?.hosts.find(
    ({ host, status }) =>
      host === "pi" && (status === "installed" || status === "updated"),
  )?.status;
  const switched = (["hosted", "local"] as const).map((transport) => ({
    transport,
    hosts:
      report?.hosts
        .filter(
          (entry) =>
            modesKnown &&
            entry.status === "updated" &&
            entry.transportChanged &&
            entry.transport === transport,
        )
        .map(({ host }) => host) ?? [],
  }));
  const kept = report?.hosts
    .filter(({ status }) => status === "installed" || status === "updated")
    .flatMap((host) => host.kept ?? []);
  const removedHost = removed
    ? report?.hosts.find(({ host }) => host === removal)
    : undefined;
  const messages = report?.hosts.filter(
    ({ message, status }) =>
      message && (status === "install_error" || status === "error"),
  );
  let buttonText = "Update plugin";
  if (pending === "update") buttonText = "Updating…";
  else if (failed === "check") buttonText = "Retry check";
  else if (failed === "update" || hasFailure)
    buttonText = "Retry plugin update";

  return (
    <section
      className="settings-group connector-card"
      aria-labelledby="connector-updates-title"
    >
      <div className="connector-card-section connector-plugin-update-header">
        <div>
          <h3 id="connector-updates-title">Thencee plugin</h3>
          <p
            role={failed === "check" ? "alert" : undefined}
            aria-live={failed === "check" ? undefined : "polite"}
          >
            {failed === "check"
              ? "Couldn’t check installed plugins."
              : report
                ? `Bundled version ${report.bundledVersion}`
                : "Checking installed plugins…"}
          </p>
        </div>
        <Button
          className="connector-action-button"
          size="sm"
          disabled={
            pending !== null ||
            !(
              hasUpdate ||
              hasFailure ||
              failed === "check" ||
              failed === "update"
            )
          }
          onClick={() =>
            void run(failed === "check" ? "check" : "update", service)
          }
        >
          {pending === "update" && <ActivityIndicator />}
          {buttonText}
        </Button>
      </div>
      <Skeleton
        id=""
        className="loading-region connector-card-section"
        data={report ?? (failed === "check" ? unavailableReport : null)}
        sample={sampleReport}
      >
        {(shown) => (
          <dl className="connector-plugin-update-status" aria-live="polite">
            {shown.hosts.map(({ host, installedVersion, status, ...entry }) => (
              <div key={host}>
                <dt>{hostNames[host]}</dt>
                <dd>
                  <span
                    role={
                      status === "install_error" && !entry.message
                        ? "alert"
                        : undefined
                    }
                  >
                    {installedVersion && status !== "not_found"
                      ? `${installedVersion} · `
                      : ""}
                    {statusLabel({
                      status,
                      installedVersion,
                      transport: modesKnown ? entry.transport : undefined,
                      switchHeld: entry.switchHeld,
                    })}
                    {status === "not_found" && entry.removable
                      ? " · Thencee plugin files remain"
                      : ""}
                    {modesKnown &&
                      entry.transport &&
                      currentPluginStatuses.has(status) && (
                        <span className="connector-plugin-mode">
                          {entry.transport === "hosted" ? (
                            <>Hosted MCP · {hostedSignIn[host]}</>
                          ) : (
                            "Local connector · Approve its request here"
                          )}
                        </span>
                      )}
                  </span>
                  {entry.removable && status !== "default_profile_required" && (
                    <Button
                      className="connector-action-button"
                      size="sm"
                      disabled={pending !== null || failed === "check"}
                      aria-label={
                        pending === "remove" && removal === host
                          ? `Removing Thencee plugin from ${hostNames[host]}`
                          : `Remove Thencee plugin from ${hostNames[host]}`
                      }
                      onClick={() => void remove(host)}
                    >
                      {pending === "remove" && removal === host && (
                        <ActivityIndicator />
                      )}
                      {pending === "remove" && removal === host
                        ? "Removing…"
                        : "Remove"}
                    </Button>
                  )}
                  {(status === "not_installed" ||
                    status === "install_error") && (
                    <Button
                      className="connector-action-button"
                      size="sm"
                      disabled={pending !== null || failed === "check"}
                      aria-label={
                        pending === host
                          ? `Installing Thencee plugin for ${hostNames[host]}`
                          : status === "install_error"
                            ? `Retry install for ${hostNames[host]}`
                            : `Install Thencee plugin for ${hostNames[host]}`
                      }
                      onClick={() => void install(host)}
                    >
                      {pending === host && <ActivityIndicator />}
                      {pending === host
                        ? "Installing…"
                        : status === "install_error"
                          ? "Retry install"
                          : "Install"}
                    </Button>
                  )}
                </dd>
              </div>
            ))}
          </dl>
        )}
      </Skeleton>
      {report?.signOuts?.map((host, index, hosts) => (
        <Fragment key={host}>
          <div
            ref={index === hosts.length - 1 ? lastSignOut : undefined}
            className="connector-card-section connector-plugin-sign-out"
          >
            <p role="status">{signOutNotices[host]}</p>
            <Button
              className="connector-action-button"
              size="sm"
              aria-label={`Done signing ${hostNames[host]} out of Thencee`}
              onClick={() => void dismissSignOut(host)}
            >
              Done
            </Button>
          </div>
          {signOutUnsaved === host && (
            <div className="connector-card-section">
              <p role="alert">
                Couldn’t save that {hostNames[host]} is signed out. Try again.
              </p>
            </div>
          )}
        </Fragment>
      ))}
      {reopen?.length ? (
        <div className="connector-card-section">
          <p aria-live="polite">
            Reopen {listFormat.format(reopen)} to use the update.
          </p>
        </div>
      ) : null}
      {installed?.length ? (
        <div className="connector-card-section">
          <p aria-live="polite">
            Reopen {listFormat.format(installed)} to use the plugin.
          </p>
        </div>
      ) : null}
      {reloadPi && (
        <div className="connector-card-section">
          <p aria-live="polite">
            Restart Pi or run /reload to use the{" "}
            {reloadPi === "updated" ? "update" : "extension"}.
          </p>
        </div>
      )}
      {switched.map(({ transport, hosts }) =>
        hosts.length ? (
          <div key={transport} className="connector-card-section">
            <p aria-live="polite">{switchNotice(hosts, transport)}</p>
          </div>
        ) : null,
      )}
      {kept?.length ? (
        <div className="connector-card-section">
          <p aria-live="polite">
            <PathText text={`Kept ${keptPaths(kept)}.`} />
          </p>
        </div>
      ) : null}
      {messages?.map(({ host, message }) => (
        <div key={host} className="connector-card-section">
          <p role="alert">
            <PathText text={message ?? ""} />
          </p>
        </div>
      ))}
      {removedHost && (
        <div className="connector-card-section">
          <p aria-live="polite">
            <PathText text={removedNote(removedHost)} />
          </p>
        </div>
      )}
      {failed === "remove" && removal && (
        <div className="connector-card-section">
          <p role="alert">
            <PathText
              text={
                reason ??
                `Couldn’t remove the Thencee plugin from ${hostNames[removal]}.`
              }
            />
          </p>
        </div>
      )}
      {failed === "update" && (
        <div className="connector-card-section">
          <p role="alert">Couldn’t finish updating the Thencee plugin.</p>
        </div>
      )}
    </section>
  );
}
