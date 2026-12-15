import {
  ArrowLeftIcon,
  ChevronRightIcon,
  ShieldUserIcon,
  UserMinusIcon,
  UsersIcon,
} from "lucide-react";
import React, { useCallback, useState } from "react";
import type { Project, Snapshot } from "../../types.js";
import {
  ItemContextMenu,
  ItemMenuButton,
  type ItemMenuAction,
} from "../ui/item-menu.js";
import { ProjectLogs } from "../projects/project-logs.js";
import { Button } from "../ui/button.js";
import { MemberPermissions } from "./member-permissions.js";
import { PermissionSetup } from "../projects/permission-setup.js";
import {
  governanceCall,
  accessNames,
  memberLabel,
  permissionSections,
  useGovernanceCatalog,
  activationRules,
} from "./project-permissions.js";
import { projectLabel } from "../workspace/project-navigation.js";
import { useToastNotice } from "../ui/toasts.js";
import { LoadingRegion } from "../ui/loading-region.js";

function MemberIdentity({ name, role }: { name: string; role: string }) {
  return (
    <>
      <UsersIcon size={16} aria-hidden="true" />
      <span>
        <strong>{name}</strong>
        <small>{role === "owner" ? "Owner" : "Member"}</small>
      </span>
      <span className="management-meta">
        {role === "owner" ? "Project owner" : "View permissions"}
      </span>
      <ChevronRightIcon size={16} aria-hidden="true" />
    </>
  );
}

function SampleMembers() {
  return (
    <section>
      <div className="management-heading">
        <div>
          <h3>Project members</h3>
          <p>Select a person to see their project permissions.</p>
        </div>
      </div>
      <div className="member-list">
        {["Project owner", "Team member", "Another member"].map(
          (name, index) => (
            <div className="member-list-entry" key={name}>
              <button type="button" className="member-row" disabled>
                <MemberIdentity
                  name={name}
                  role={index === 0 ? "owner" : "member"}
                />
              </button>
            </div>
          ),
        )}
      </div>
    </section>
  );
}

export type ManagementSection = "members" | "requests" | "logs";
export function MembersPage({
  project,
  state,
  section,
  onSection,
  onRefresh,
}: {
  project: Project;
  state: Snapshot;
  section: Exclude<ManagementSection, "requests">;
  onSection: (section: ManagementSection) => void;
  onRefresh: () => Promise<void>;
}) {
  const {
    data: catalog,
    error: loadError,
    reload: load,
  } = useGovernanceCatalog(project.id, project.policyRevision);
  const [member, setMember] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [actionError, setError] = useState("");
  const error =
    actionError ||
    (loadError ? `Could not load members and permissions. ${loadError}` : "");
  const setMessage = useToastNotice();
  const [removing, setRemoving] = useState<string | null>(null);
  const call = useCallback(
    <T,>(action: string, input: Record<string, unknown> = {}) =>
      governanceCall<T>(action, { projectId: project.id, ...input }),
    [project.id],
  );
  const refresh = async () => {
    await load();
    await onRefresh();
  };
  const run = async (fn: () => Promise<unknown>) => {
    if (busy) return;
    setBusy(true);
    setError("");
    setMessage("");
    try {
      await fn();
      await refresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };
  const name = (id: string) => memberLabel(id, state.user, catalog?.members);
  const selected = catalog?.members.find((item) => item.id === member);
  return (
    <section className="members-page" aria-label="Manage">
      <div className="management-content">
        <div className="management-heading">
          <div>
            <h2>{projectLabel(project)}</h2>
            <p>Project activity.</p>
          </div>
          <Button
            size="sm"
            variant="tertiary"
            disabled={busy}
            onClick={() => void run(load)}
          >
            Refresh
          </Button>
        </div>
        <div className="management-toolbar">
          {(section === "logs" ||
            (section === "members" && member !== null)) && (
            <Button
              size="sm"
              variant="secondary"
              className="management-back"
              onClick={() => {
                if (section === "logs") onSection("members");
                else {
                  setMember(null);
                  setRemoving(null);
                }
              }}
            >
              <ArrowLeftIcon size={16} aria-hidden="true" />
              Back to Members
            </Button>
          )}
        </div>
        {error && <p role="alert">{error}</p>}
        {removing && catalog && (
          <section
            className="permission-card"
            aria-label="Confirm member removal"
          >
            <h3>Remove {name(removing)}?</h3>
            <p>Their private local work stays on their Mac.</p>
            <div className="actions">
              <Button
                className="management-danger"
                variant="secondary"
                disabled={busy}
                onClick={() =>
                  void run(async () => {
                    await call("remove-member", {
                      userId: removing,
                      expectedPolicyRevision: catalog.policyRevision,
                    });
                    if (member === removing) setMember(null);
                    setRemoving(null);
                    setMessage("Member removed from the project.");
                  })
                }
              >
                Confirm removal
              </Button>
              <Button
                variant="tertiary"
                disabled={busy}
                onClick={() => setRemoving(null)}
              >
                Cancel
              </Button>
            </div>
          </section>
        )}

        <LoadingRegion
          id={`management:${project.id}:${section}`}
          label="Loading members and permissions…"
          loading={!catalog && !error}
          error={
            !catalog && error ? (
              <p>
                If this service does not support member permissions, update the
                Thencee service and try again.
              </p>
            ) : undefined
          }
        >
          {!catalog ? (
            section === "members" ? (
              <SampleMembers />
            ) : (
              <p>Loading project access…</p>
            )
          ) : (
            <>
              {!catalog.governed && (
                <PermissionSetup
                  catalog={catalog}
                  queuedChanges={
                    state.outbox.filter((item) => item.project === project.id)
                      .length
                  }
                  busy={busy}
                  onEnable={() =>
                    void run(async () => {
                      await call("activate", {
                        expectedPolicyRevision: catalog.policyRevision,
                        rules: activationRules,
                      });
                    })
                  }
                />
              )}
              {section === "logs" ? (
                <ProjectLogs call={call} />
              ) : section === "members" ? (
                <>
                  {member === null ? (
                    <section aria-label="Project members">
                      <div className="management-heading">
                        <div>
                          <h3>
                            {catalog.members.length}{" "}
                            {catalog.members.length === 1
                              ? "member"
                              : "members"}
                          </h3>
                          <p>
                            Select a person to see what they can view, add, or
                            edit.
                          </p>
                        </div>
                        {catalog.owner && catalog.governed && (
                          <Button
                            variant="secondary"
                            size="sm"
                            onClick={() => setMember("")}
                          >
                            Default member permissions
                          </Button>
                        )}
                      </div>
                      <div className="member-list">
                        {catalog.members.map((item) => {
                          const actions: ItemMenuAction[] = [
                            {
                              id: "permissions",
                              icon: ShieldUserIcon,
                              label:
                                catalog.owner && item.role !== "owner"
                                  ? "Edit permissions"
                                  : "View permissions",
                              onSelect: () => {
                                setMember(item.id);
                                setRemoving(null);
                              },
                            },
                          ];
                          if (catalog.owner && item.role !== "owner")
                            actions.push({
                              id: "remove",
                              label: "Remove member",
                              icon: UserMinusIcon,
                              danger: true,
                              separator: true,
                              disabled: busy,
                              onSelect: () => setRemoving(item.id),
                            });
                          return (
                            <ItemContextMenu
                              key={item.id}
                              actions={actions}
                              label={`Actions for ${name(item.id)}`}
                            >
                              <div className="member-list-entry">
                                <button
                                  type="button"
                                  className="member-row"
                                  onClick={() => {
                                    setMember(item.id);
                                    setRemoving(null);
                                  }}
                                >
                                  <MemberIdentity
                                    name={name(item.id)}
                                    role={item.role}
                                  />
                                </button>
                                {catalog.owner && item.role !== "owner" && (
                                  <ItemMenuButton
                                    actions={actions}
                                    label={`Manage ${name(item.id)}`}
                                    disabled={busy}
                                  />
                                )}
                              </div>
                            </ItemContextMenu>
                          );
                        })}
                      </div>
                      <p className="management-note">
                        Names use account profiles, with email as a fallback.
                      </p>
                    </section>
                  ) : (
                    <section aria-label="Selected member">
                      {member && !selected ? (
                        <p>
                          This person is no longer a member of this project.
                        </p>
                      ) : selected?.role === "owner" ? (
                        <section className="permission-card">
                          <h3>{name(selected.id)}</h3>
                          <p>Owner</p>
                          <p>
                            Owners administer project members and shared
                            content.
                          </p>
                        </section>
                      ) : catalog.owner && catalog.governed ? (
                        <>
                          <MemberPermissions
                            key={member}
                            catalog={catalog}
                            member={member}
                            name={
                              member
                                ? name(member)
                                : "Default member permissions"
                            }
                            call={call}
                            onSaved={refresh}
                            disabled={busy}
                          />
                        </>
                      ) : (
                        <section className="permission-card">
                          <h3>
                            {member ? name(member) : "Member permissions"}
                          </h3>
                          <p>
                            {member === state.user
                              ? "Your shared project access. An owner can change these permissions."
                              : "A project owner manages this member's permissions."}
                          </p>
                          {member === state.user &&
                            catalog.governed &&
                            permissionSections.map((item) => (
                              <div className="governance-row" key={item.id}>
                                <span>{item.label}</span>
                                <span>
                                  {[
                                    ...new Set(
                                      item.classes.map(
                                        (category) =>
                                          accessNames[
                                            catalog.access[category]?.mode ??
                                              "hidden"
                                          ],
                                      ),
                                    ),
                                  ].join(" / ")}
                                </span>
                              </div>
                            ))}
                        </section>
                      )}
                    </section>
                  )}
                </>
              ) : null}
            </>
          )}
        </LoadingRegion>
      </div>
    </section>
  );
}
