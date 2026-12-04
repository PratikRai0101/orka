import { useEffect, useSyncExternalStore } from "react";
import { Skeleton } from "skullet/react";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { invoke } from "../platform/product-command.js";

const hostNames = {
  codex: "Codex",
  claude: "Claude Code",
} as const;

type PluginHost = keyof typeof hostNames;

interface PluginHostUpdate {
  host: PluginHost;
  status:
    | "not_installed"
    | "update_available"
    | "up_to_date"
    | "managed_elsewhere"
    | "disabled"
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
}

export interface PluginUpdateStatus {
  bundledVersion: string;
  hosts: PluginHostUpdate[];
}

const statusLabels: Record<PluginHostUpdate["status"], string> = {
  not_installed: "Not installed",
  update_available: "Update available",
  up_to_date: "Up to date",
  managed_elsewhere: "Update from its original marketplace",
  disabled: "Enable the plugin in Codex to update it here",
  unavailable: "Plugin controls unavailable",
  updated: "Updated",
  error: "Couldn’t update",
  installed: "Installed",
  install_error: "Couldn’t install",
  marketplace_conflict: "The local Orka marketplace name is already in use",
  app_location_required: "Move Orka to Applications and reopen it to install",
  default_profile_required: "Open the default Orka profile to install",
  host_update_required: "Update the command-line tools to install",
  package_update_required: "Update the local plugin package to install",
  newer_package: "Update Orka to use the newer local plugin package",
};

const sampleReport: PluginUpdateStatus = {
  bundledVersion: "0.0.0",
  hosts: [
    { host: "codex", status: "up_to_date", installedVersion: "0.0.0" },
    { host: "claude", status: "up_to_date", installedVersion: "0.0.0" },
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

type Action = "check" | "update";

interface PluginState {
  report: PluginUpdateStatus | null;
  pending: Action | PluginHost | null;
  failed: Action | null;
}

// Native plugin operations outlive the Settings card that starts them.
let pluginState: PluginState = { report: null, pending: null, failed: null };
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

async function run(action: Action) {
  if (pluginState.pending) return;
  setPluginState({ pending: action, failed: null });
  try {
    const result = await invoke<PluginUpdateStatus>(
      action === "check" ? "plugin_update_status" : "update_orka_plugins",
    );
    const previous = pluginState.report;
    const hosts = result.hosts.map<PluginHostUpdate>((host) => {
      const old = previous?.hosts.find((entry) => entry.host === host.host);
      if (
        action === "update" &&
        host.status === "unavailable" &&
        (old?.status === "update_available" ||
          old?.status === "package_update_required" ||
          old?.status === "error")
      ) {
        return { ...host, status: "error" };
      }
      // Keep the reopen guidance while the native check confirms the same version.
      if (
        (host.status === "up_to_date" &&
          (old?.status === "updated" || old?.status === "installed") &&
          old.installedVersion === host.installedVersion) ||
        (host.status === "not_installed" && old?.status === "install_error")
      ) {
        return old;
      }
      return host;
    });
    setPluginState({ report: { ...result, hosts }, pending: null });
  } catch {
    setPluginState({ failed: action, pending: null });
  }
}

async function install(host: PluginHost) {
  const { report, pending, failed } = pluginState;
  if (!report || pending || failed === "check") return;
  setPluginState({ pending: host });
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
  const hosts = report.hosts.map((entry) =>
    entry.host === host ? outcome : entry,
  );
  setPluginState({ report: { ...report, hosts }, pending: null });
}

export function SettingsPluginUpdates() {
  const { report, pending, failed } = useSyncExternalStore(
    subscribe,
    getPluginState,
  );

  useEffect(() => {
    void run("check");
  }, []);

  const hasUpdate = report?.hosts.some(
    ({ status }) =>
      status === "update_available" || status === "package_update_required",
  );
  const hasFailure = report?.hosts.some(({ status }) => status === "error");
  const reopen = report?.hosts
    .filter(({ status }) => status === "updated")
    .map(({ host }) => hostNames[host]);
  const installed = report?.hosts
    .filter(({ status }) => status === "installed")
    .map(({ host }) => hostNames[host]);
  let buttonText = "Update Orka Plugin";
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
          <h3 id="connector-updates-title">Orka plugin</h3>
          <p
            role={failed === "check" ? "alert" : undefined}
            aria-live={failed === "check" ? undefined : "polite"}
          >
            {failed === "check"
              ? "Couldn’t check installed plugins."
              : report
                ? `Version ${report.bundledVersion} included with Orka`
                : "Checking installed plugins…"}
          </p>
        </div>
        <Button
          className="connector-action-button"
          size="sm"
          disabled={pending !== null || !(hasUpdate || hasFailure || failed)}
          onClick={() => void run(failed === "check" ? "check" : "update")}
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
            {shown.hosts.map(({ host, installedVersion, status }) => (
              <div key={host}>
                <dt>{hostNames[host]}</dt>
                <dd>
                  <span role={status === "install_error" ? "alert" : undefined}>
                    {installedVersion ? `${installedVersion} · ` : ""}
                    {statusLabels[status]}
                  </span>
                  {(status === "not_installed" ||
                    status === "install_error") && (
                    <Button
                      className="connector-action-button"
                      size="sm"
                      disabled={pending !== null || failed === "check"}
                      aria-label={
                        pending === host
                          ? `Installing Orka plugin for ${hostNames[host]}`
                          : status === "install_error"
                            ? `Retry install for ${hostNames[host]}`
                            : `Install Orka plugin for ${hostNames[host]}`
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
      {reopen?.length ? (
        <div className="connector-card-section">
          <p aria-live="polite">
            Reopen {reopen.join(" and ")} to use the update.
          </p>
        </div>
      ) : null}
      {installed?.length ? (
        <div className="connector-card-section">
          <p aria-live="polite">
            Reopen {installed.join(" and ")} to use the plugin.
          </p>
        </div>
      ) : null}
      {failed === "update" && (
        <div className="connector-card-section">
          <p role="alert">Couldn’t finish updating the Orka plugin.</p>
        </div>
      )}
    </section>
  );
}
