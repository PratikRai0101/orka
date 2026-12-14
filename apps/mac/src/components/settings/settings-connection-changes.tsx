import { useCallback, useEffect, useMemo, useState } from "react";
import type { Project, ProjectMember, Snapshot } from "../../types.js";
import { invoke } from "../platform/product-command.js";
import { inactiveReason } from "../projects/project-inactive.js";
import { Button } from "../ui/button.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { projectLabel } from "../workspace/project-navigation.js";
import {
  connectionName,
  countLabel,
  listConnections,
  listOwnConnections,
  revertProblem,
  seatConnections,
  type RevertCall,
  type RevertConnection,
} from "./connection-changes-model.js";
import {
  ConnectionChangesReview,
  type ReviewSource,
} from "./connection-changes-review.js";
import { MemberIdentity, memberName } from "./member-identity.js";
import { useSettingsQuery } from "./use-settings-query.js";

function useConnectionReverts(user: string | null, service?: string) {
  const scope = `${user ?? ""}\0${service ?? ""}`;
  const [supported, setSupported] = useState("");
  useEffect(() => {
    if (!user || !service) return;
    let active = true;
    void invoke<{ connectionReverts?: number }>("auth_capabilities", {
      apiUrl: service,
    })
      .then((instance) => {
        if (active && instance?.connectionReverts === 1) setSupported(scope);
      })
      .catch(() => undefined);
    return () => {
      active = false;
    };
  }, [user, service, scope]);
  const call = useMemo<RevertCall | null>(
    () =>
      user && service
        ? <T,>(input: Record<string, unknown>) =>
            invoke<T>("settings_command", {
              action: "connection-revert",
              context: { user, service },
              input,
            })
        : null,
    [user, service],
  );
  return supported === scope ? call : null;
}

function FailedCheck({
  error,
  className,
  onRetry,
}: {
  error: string;
  className?: string;
  onRetry: () => void;
}) {
  return (
    <p role="alert" className={className}>
      Couldn’t check cloud connections: {revertProblem(error)}.{" "}
      <Button size="sm" onClick={onRetry}>
        Retry
      </Button>
    </p>
  );
}

type OwnConnection = Awaited<ReturnType<typeof listOwnConnections>>[number];
const sampleConnections: OwnConnection[] = [
  {
    connectionId: "sample-1",
    authorId: "sample",
    revoked: false,
    client: "Cursor",
    projectIds: ["sample"],
    duplicateName: false,
  },
  {
    connectionId: "sample-2",
    authorId: "sample",
    revoked: true,
    client: "Claude",
    projectIds: ["sample"],
    duplicateName: false,
  },
];

export function SettingsConnectionChanges({ state }: { state: Snapshot }) {
  const user = state.user;
  const call = useConnectionReverts(user, state.config?.apiUrl);
  const projects = state.projects ?? [];
  const projectIds = projects
    .filter((project) => !inactiveReason(project))
    .map((project) => project.id)
    .join("\0");
  const load = useCallback(async () => {
    if (!call || !user) return null;
    return listOwnConnections(
      call,
      projectIds ? projectIds.split("\0") : [],
      user,
    );
  }, [call, user, projectIds]);
  const query = useSettingsQuery(load);
  const [review, setReview] = useState<ReviewSource | null>(null);
  if (!call) return null;
  const projectName = (id: string) => {
    const project = projects.find((candidate) => candidate.id === id);
    return project ? projectLabel(project) : "Project";
  };
  return (
    <section
      className="settings-group connector-card"
      aria-labelledby="connection-changes-title"
    >
      <div className="connector-card-section">
        <h3 id="connection-changes-title">Changes from cloud connections</h3>
        <p>
          Revert Team changes that your cloud assistant connections and their
          CLI sign-ins made. Only me items aren’t included.
        </p>
      </div>
      <LoadingRegion
        id="settings-connection-changes"
        label="Checking cloud connections…"
        className="connection-changes-region"
        data={query.data}
        sample={sampleConnections}
        loading={!query.data && !query.error}
        empty={query.data?.length === 0}
        emptyMessage={
          <p className="connector-card-section">
            No cloud connections changed Team items in your projects.
          </p>
        }
        error={
          !query.data && query.error ? (
            <FailedCheck
              error={query.error}
              className="connector-card-section"
              onRetry={() => void query.refresh()}
            />
          ) : undefined
        }
      >
        {(connections) => (
          <ul
            className="connection-changes-rows"
            aria-label="Cloud connections with changes"
          >
            {connections.map((connection) => {
              const name = connectionName(connection);
              const names = connection.projectIds.map(projectName).sort();
              const meta = [
                names.join(", "),
                connection.duplicateName &&
                  `ID ${connection.connectionId.slice(0, 8)}`,
                connection.revoked && "Revoked",
              ]
                .filter(Boolean)
                .join(" · ");
              return (
                <li
                  key={connection.connectionId}
                  className="connector-card-section connector-session"
                >
                  <div className="connection-changes-identity">
                    <h3 title={name}>{name}</h3>
                    <p title={meta}>{meta}</p>
                  </div>
                  <Button
                    size="sm"
                    onClick={() =>
                      setReview({
                        label: `${name} · ${names.join(", ")}`,
                        targets: connection.projectIds.map((projectId) => ({
                          projectId,
                          connectionId: connection.connectionId,
                        })),
                      })
                    }
                  >
                    Revert changes…
                  </Button>
                </li>
              );
            })}
          </ul>
        )}
      </LoadingRegion>
      {query.error && query.data && (
        <FailedCheck
          error={query.error}
          className="connector-card-section"
          onRetry={() => void query.refresh()}
        />
      )}
      {query.extended && (
        <p className="connector-card-section">
          Still checking cloud connections. You can use the other settings.
        </p>
      )}
      {review && (
        <ConnectionChangesReview
          call={call}
          source={review}
          projectName={projectName}
          onClose={() => setReview(null)}
        />
      )}
    </section>
  );
}

type Seat = ReturnType<typeof seatConnections>[number];
const sampleSeats: Seat[] = [
  { authorId: "sample-1", connections: [] },
  { authorId: "sample-2", connections: [] },
];

export function ProjectConnectionChanges({
  state,
  project,
  members,
}: {
  state: Snapshot;
  project: Project;
  members: ProjectMember[];
}) {
  const call = useConnectionReverts(state.user, state.config?.apiUrl);
  const projectId = project.id;
  const load = useCallback(async () => {
    if (!call) return null;
    return seatConnections(await listConnections(call, projectId));
  }, [call, projectId]);
  const query = useSettingsQuery(load);
  const [review, setReview] = useState<
    (ReviewSource & { connections: RevertConnection[] }) | null
  >(null);
  if (!call) return null;
  const titleId = `connection-changes-${projectId}`;
  return (
    <section aria-labelledby={titleId} className="connection-changes-seats">
      <div>
        <h3 id={titleId}>Changes from cloud connections</h3>
        <p>
          Revert Team changes that members’ cloud assistant connections and
          their CLI sign-ins made in this project.
        </p>
      </div>
      <LoadingRegion
        id={`settings-seat-changes:${projectId}`}
        label="Checking cloud connections…"
        data={query.data}
        sample={sampleSeats}
        loading={!query.data && !query.error}
        empty={query.data?.length === 0}
        emptyMessage={
          <p>No cloud connections changed Team items in this project.</p>
        }
        error={
          !query.data && query.error ? (
            <FailedCheck
              error={query.error}
              onRetry={() => void query.refresh()}
            />
          ) : undefined
        }
      >
        {(seats) => (
          <ul
            className="settings-group settings-member-list"
            aria-label="Members with connection changes"
          >
            {seats.map((seat) => {
              const current = members.find(
                (candidate) => candidate.id === seat.authorId,
              );
              const member = current ?? {
                id: seat.authorId,
                role: "member" as const,
                name: "Former member",
              };
              const email = state.accountProfile?.email;
              const name = memberName(member, state.user, email);
              const count = countLabel(
                seat.connections.length,
                "connection",
                "connections",
              );
              return (
                <li key={seat.authorId} className="settings-member-row">
                  <MemberIdentity
                    member={member}
                    user={state.user}
                    userEmail={email}
                    detail={
                      current
                        ? count
                        : `${count} · ID ${seat.authorId.slice(0, 8)}`
                    }
                  />
                  <div className="settings-member-controls">
                    <Button
                      size="sm"
                      onClick={() =>
                        setReview({
                          label: `${name} · ${projectLabel(project)}`,
                          connections: seat.connections,
                          targets: seat.connections.map(({ connectionId }) => ({
                            projectId,
                            connectionId,
                          })),
                        })
                      }
                    >
                      Revert changes…
                    </Button>
                  </div>
                </li>
              );
            })}
          </ul>
        )}
      </LoadingRegion>
      {query.error && query.data && (
        <FailedCheck error={query.error} onRetry={() => void query.refresh()} />
      )}
      {query.extended && (
        <p>Still checking cloud connections. You can use the other settings.</p>
      )}
      {review && (
        <ConnectionChangesReview
          call={call}
          source={review}
          projectName={() => projectLabel(project)}
          connectionLabel={(id) => {
            const name = connectionName(
              review.connections.find(
                (connection) => connection.connectionId === id,
              ) ?? {},
            );
            const shared = review.connections.some(
              (other) =>
                other.connectionId !== id && connectionName(other) === name,
            );
            return shared ? `${name} · ID ${id.slice(0, 8)}` : name;
          }}
          onClose={() => setReview(null)}
        />
      )}
    </section>
  );
}
