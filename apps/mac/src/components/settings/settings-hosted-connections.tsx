import { useCallback, useEffect, useState } from "react";
import { ExternalLinkIcon } from "lucide-react";
import type { Snapshot } from "../../types.js";
import { invoke } from "../platform/product-command.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { revertProblem } from "./connection-changes-model.js";
import { useSettingsQuery } from "./use-settings-query.js";

export interface HostedConnection {
  id: string;
  clientName: string;
  expiresAt: string;
  lastUsedAt: string | null;
  expired: boolean;
}

type HostedConnections =
  | { hostedMcp: false }
  | {
      hostedMcp: true;
      manageUrl: string | null;
      connections: HostedConnection[];
      projectsWithHostedMcpOff: string[];
    };

const sampleConnections: HostedConnection[] = [
  {
    id: "sample-1",
    clientName: "Claude Code",
    expiresAt: "2026-01-31T12:00:00Z",
    lastUsedAt: "2026-01-02T12:00:00Z",
    expired: false,
  },
  {
    id: "sample-2",
    clientName: "Codex",
    expiresAt: "2026-01-31T12:00:00Z",
    lastUsedAt: null,
    expired: false,
  },
];

const listFormat = new Intl.ListFormat("en", { type: "conjunction" });
const dayFormat = new Intl.DateTimeFormat(undefined, {
  month: "short",
  day: "numeric",
  year: "numeric",
});

const day = (value: string) => {
  const time = Date.parse(value);
  return Number.isFinite(time) ? dayFormat.format(time) : "—";
};

const details = ({ lastUsedAt, expiresAt, expired }: HostedConnection) =>
  `${lastUsedAt ? `Last used ${day(lastUsedAt)}` : "Never used"} · ${expired ? "Expired" : "Expires"} ${day(expiresAt)}`;

function projectsOff(names: readonly string[], manageable: boolean) {
  const shown =
    names.length > 3
      ? [...names.slice(0, 3), `${names.length - 3} more`]
      : names;
  const one = names.length === 1;
  return `Hosted MCP is off for ${one ? "a project" : `${names.length} projects`} you own: ${listFormat.format(shown)}. Assistants can’t use ${one ? "it" : "them"} until you turn it on${manageable ? " from Manage" : ""}.`;
}

function useHostedMcp(user: string | null, service?: string) {
  const scope = `${user ?? ""}\0${service ?? ""}`;
  const [offered, setOffered] = useState("");
  useEffect(() => {
    if (!user || !service) return;
    let active = true;
    void invoke<{ hostedMcpServer?: unknown }>("auth_capabilities", {
      apiUrl: service,
    })
      .then((instance) => {
        if (active && instance?.hostedMcpServer) setOffered(scope);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [user, service, scope]);
  return offered === scope;
}

export function SettingsHostedConnections({ state }: { state: Snapshot }) {
  const user = state.user;
  const service = state.config?.apiUrl;
  const offered = useHostedMcp(user, service);
  const load = useCallback(async () => {
    if (!offered || !user || !service) return null;
    return invoke<HostedConnections>("settings_command", {
      action: "hosted-connections",
      context: { user, service },
    });
  }, [offered, user, service]);
  const query = useSettingsQuery(load);
  const [openError, setOpenError] = useState("");
  if (!offered || query.data?.hostedMcp === false) return null;
  const listed = query.data?.hostedMcp ? query.data : null;
  const manageUrl = listed?.manageUrl;
  const account =
    state.accountProfile?.email || state.accountProfile?.displayName;
  const manage = (url: string) => {
    setOpenError("");
    void invoke("open_web_link", { url }).catch(() =>
      setOpenError(
        `Couldn’t open your browser. Open ${url} to manage hosted connections.`,
      ),
    );
  };
  return (
    <section
      className="settings-group connector-card"
      aria-labelledby="hosted-connections-title"
    >
      <div className="connector-card-section connector-plugin-update-header">
        <div>
          <h3 id="hosted-connections-title">
            {account
              ? `Hosted connections for ${account}`
              : "Hosted connections"}
          </h3>
          <p>Assistants appear here once they sign in through Hosted MCP.</p>
        </div>
        {manageUrl && (
          <Button
            className="connector-action-button"
            size="sm"
            onClick={() => manage(manageUrl)}
          >
            Manage
            <Icon icon={ExternalLinkIcon} />
          </Button>
        )}
      </div>
      <LoadingRegion
        id="settings-hosted-connections"
        label="Checking hosted connections…"
        className="hosted-connections-region"
        data={listed?.connections ?? null}
        sample={sampleConnections}
        loading={!listed && !query.error}
        empty={listed?.connections.length === 0}
        emptyMessage={
          <p className="connector-card-section">
            No assistants have signed in yet.
          </p>
        }
        error={
          !listed && query.error ? (
            <p role="alert" className="connector-card-section">
              Couldn’t check hosted connections: {revertProblem(query.error)}.{" "}
              <Button size="sm" onClick={() => void query.refresh()}>
                Retry
              </Button>
            </p>
          ) : undefined
        }
      >
        {(connections) => (
          <ul className="hosted-connections-list">
            {connections.map((connection) => (
              <li
                key={connection.id}
                className="connector-card-section connector-session"
              >
                <div>
                  <h3>{connection.clientName}</h3>
                  <p>{details(connection)}</p>
                </div>
              </li>
            ))}
          </ul>
        )}
      </LoadingRegion>
      {query.extended && (
        <p className="connector-card-section">
          Still checking hosted connections. You can use the other settings.
        </p>
      )}
      {listed && listed.projectsWithHostedMcpOff.length > 0 && (
        <div className="connector-card-section">
          <p>
            {projectsOff(listed.projectsWithHostedMcpOff, Boolean(manageUrl))}
          </p>
        </div>
      )}
      {openError && (
        <div className="connector-card-section">
          <p role="alert">{openError}</p>
        </div>
      )}
    </section>
  );
}
