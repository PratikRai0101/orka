import { createRequestId } from "../../lib/request-id.js";
import { DesktopUsageScreen } from "../platform/desktop-usage.js";
import {
  BookOpenIcon,
  ListTodoIcon,
  LockIcon,
  MessagesSquareIcon,
  ZapIcon,
} from "lucide-react";
import {
  forwardRef,
  useCallback,
  useEffect,
  useImperativeHandle,
  useRef,
  useState,
} from "react";
import { invoke } from "../platform/product-command.js";
import {
  defaultProjectRules,
  type AccessMode,
  type ClassRule,
  type ProjectRules,
} from "@portable/protocol";
import type { KnowledgeRole, Project, Snapshot } from "../../types.js";
import {
  governanceCall,
  memberLabel,
  type GovernanceCatalog,
} from "../access/project-permissions.js";
import { Button } from "../ui/button.js";
import { resourceDisplayTitle } from "../library/resource-presentation.js";
import { PermissionSelect } from "../access/permission-select.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Skeleton } from "skullet/react";
import { Modal } from "../ui/modal.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { KnowledgeRoleSeats, ReviewRoles } from "./settings-knowledge-roles.js";
import type {
  KnowledgeRoleChange,
  KnowledgeRolesConversion,
  KnowledgeRolesPreview,
} from "./knowledge-roles-model.js";
import { sampleMembers } from "./settings-members.js";
import { serviceMessage, serviceStatus } from "../sync/sync-issues.js";
import {
  SettingsHeading,
  settingsScope,
  type SettingsEditor,
} from "./settings-shared.js";
import { useWorkspaceQuery } from "../platform/use-workspace-query.js";
import { SettingsPrivateSaving } from "./settings-private-saving.js";
import {
  accessLabel,
  accessOptions,
  categories,
  categoryNames,
  copyPolicies,
  defaultPolicies,
  existingAccessNames,
  permissionDrafts,
  policyComparison,
  type Access,
  type PolicyDraft,
  type PolicySubmission,
  type RolePolicies,
  readOnlyNotice,
} from "./settings-permission-model.js";

const icons = {
  memory: BookOpenIcon,
  session: MessagesSquareIcon,
  plan: ListTodoIcon,
  skill: ZapIcon,
};
type Migration = {
  migrationHash: string;
  policyRevision: number;
  proposed: RolePolicies;
  previous: {
    project: {
      governed: boolean;
      policy: Partial<ProjectRules> | null;
    };
    members: { user_id: string; role: string }[];
    memberRules: {
      user_id: string;
      class: keyof ProjectRules;
      rule: ClassRule;
    }[];
    resourceRules: {
      user_id: string;
      resource_id: string;
      rule: { mode: string };
    }[];
    pending: { id: string; payload: { title: string; type: string } }[];
  };
};
type SaveResult = {
  policies: RolePolicies;
  policyRevision: number;
  operationId: string;
};
type Phase =
  | "idle"
  | "saving"
  | "checking"
  | "retry"
  | "saved"
  | "failed"
  | "loading-latest";
const newItemNames: Record<ClassRule["create"], string> = {
  hidden: "Cannot add",
  suggest: "Suggest for approval",
  publish: "Publish directly",
};
const roleAccess: Record<
  Access,
  { mode: AccessMode; create: ClassRule["create"] }
> = {
  none: { mode: "hidden", create: "hidden" },
  read: { mode: "read", create: "hidden" },
  add: { mode: "hidden", create: "publish" },
  write: { mode: "publish", create: "publish" },
};

export function RoleTables({
  policies,
  editable,
  locked,
  onChange,
  pending = false,
  scope = "",
  unavailable = false,
}: {
  policies: RolePolicies | null;
  editable: boolean;
  locked: boolean;
  onChange: (value: RolePolicies) => void;
  pending?: boolean;
  scope?: string;
  unavailable?: boolean;
}) {
  return (
    <div className="settings-role-tables" aria-busy={pending || undefined}>
      <span className="sr-only" role={pending ? "status" : undefined}>
        {pending ? "Loading role permissions…" : ""}
      </span>
      {(["owner", "admin", "member"] as const).map((role) => (
        <section
          key={role}
          aria-label={`${role[0].toUpperCase() + role.slice(1)} permissions`}
        >
          <h3>{role[0].toUpperCase() + role.slice(1)}</h3>
          <table className="settings-group settings-policy-table">
            <tbody>
              {categories.map((category) => {
                const Icon = icons[category];
                const memoryDefault = category === "memory" && role !== "owner";
                const label = memoryDefault
                  ? "Default memory access"
                  : categoryNames[category];
                const controlLabel = memoryDefault
                  ? label.toLowerCase()
                  : `${label} access`;
                return (
                  <tr key={category}>
                    <th scope="row">
                      <Icon size={16} aria-hidden="true" />
                      {label}
                    </th>
                    <td>
                      {role === "owner" ? (
                        <span className="settings-fixed-access">
                          Full access
                          <LockIcon size={14} aria-hidden="true" />
                        </span>
                      ) : unavailable ? (
                        <span>Unavailable</span>
                      ) : (
                        <Skeleton
                          id={`${scope}:${role}:${category}`}
                          data={policies?.[role][category] ?? null}
                          sample={defaultPolicies[role][category]}
                          loading={pending}
                        >
                          {(value) =>
                            editable ? (
                              <PermissionSelect
                                label={`${role === "admin" ? "Admin" : "Member"} ${controlLabel}`}
                                value={value}
                                valueLabel={accessLabel(value, category)}
                                options={accessOptions(category)}
                                disabled={locked || pending}
                                onChange={(value) => {
                                  if (policies)
                                    onChange({
                                      ...policies,
                                      [role]: {
                                        ...policies[role],
                                        [category]: value,
                                      },
                                    });
                                }}
                              />
                            ) : (
                              <span className="settings-readonly-access">
                                {accessLabel(value, category)}
                              </span>
                            )
                          }
                        </Skeleton>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </section>
      ))}
    </div>
  );
}

export const SettingsPermissions = forwardRef<
  SettingsEditor,
  { state: Snapshot; project: Project; startSettingsSave: () => () => void }
>(function SettingsPermissions({ state, project, startSettingsSave }, ref) {
  const scope = settingsScope(state, project.id),
    user = state.user,
    service = state.config?.apiUrl,
    projectId = project.id;
  const call = useCallback(
    <T,>(action: string, input: Record<string, unknown> = {}) =>
      governanceCall<T>(action, { projectId, ...input }),
    [projectId],
  );
  const load = async () => {
    const [catalog, capabilities] = await Promise.all([
      call<GovernanceCatalog>("catalog"),
      invoke<{
        rolePolicies?: number;
        policyOperations?: number;
        oneSpace?: number;
        knowledgeRoles?: number;
      }>("settings_command", {
        action: "capabilities",
        context: { user, service },
      }),
    ]);
    return {
      catalog,
      supported:
        capabilities.rolePolicies === 1 && capabilities.policyOperations === 1,
      oneSpace: capabilities.oneSpace === 1,
      knowledgeRoles: capabilities.knowledgeRoles === 1,
    };
  };
  const query = useWorkspaceQuery(
    ["permissions", projectId],
    load,
    null,
    project.policyRevision,
  );
  const [record, setRecord] = useState<PolicyDraft | null>(
    () => permissionDrafts.get(scope) ?? null,
  );
  const [phase, setPhase] = useState<Phase>(
    record?.submission ? "retry" : "idle",
  );
  const [error, setError] = useState(""),
    [lost, setLost] = useState(false);
  const [migration, setMigration] = useState<Migration | null>(null),
    [migrationOpen, setMigrationOpen] = useState(false),
    [ack, setAck] = useState(false);
  const [conflict, setConflict] = useState<{
    latest: SaveResult;
    choices: Record<string, "draft" | "latest">;
  } | null>(null);
  const [roleReview, setRoleReview] = useState<KnowledgeRolesPreview | null>(
      null,
    ),
    [loadingReview, setLoadingReview] = useState(false),
    [roleBusy, setRoleBusy] = useState(""),
    [notice, setNotice] = useState("");
  const active = useRef(true),
    locked = useRef(false),
    current = useRef(record),
    heading = useRef<HTMLHeadingElement>(null),
    focusHeading = useRef(false),
    outcomeOnceReviewCloses = useRef<
      { notice: string } | { lost: true } | null
    >(null),
    wasOwner = useRef(false);
  current.current = record;
  if (project.role === "owner") wasOwner.current = true;
  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, [scope]);
  useEffect(() => {
    if (record) permissionDrafts.set(scope, record);
  }, [scope, record]);
  useEffect(() => {
    const catalog = query.data?.catalog;
    if (catalog?.knowledgeRoles) {
      if (current.current) {
        permissionDrafts.delete(scope);
        setRecord(null);
        setPhase("idle");
        setError("");
      }
    } else if (
      catalog?.rolePolicies &&
      !current.current?.submission &&
      (!current.current ||
        JSON.stringify(current.current.draft) ===
          JSON.stringify(current.current.baseline))
    )
      setRecord({
        baseline: catalog.rolePolicies,
        draft: catalog.rolePolicies,
        revision: catalog.policyRevision,
      });
    if (wasOwner.current && catalog && !catalog.owner) setLost(true);
  }, [query.data, scope]);
  const catalog = query.data?.catalog;
  const converted = Boolean(
    catalog ? catalog.knowledgeRoles : project.knowledgeRoles,
  );
  const rolesOffered =
    Boolean(query.data?.knowledgeRoles) && !converted && !notice;
  const convertedButRolesUnloaded =
    Boolean(notice) && !converted && Boolean(query.error);
  const pageNotice = convertedButRolesUnloaded
    ? "This project now uses knowledge roles, but Thencee couldn’t load the roles. Retry, then check each person’s role."
    : notice;
  const owner =
    project.role === "owner" && Boolean(query.data?.catalog.owner) && !lost;
  const rolesOwner = project.role === "owner" && Boolean(catalog?.owner);
  const rolesAdmin = project.role === "admin" && catalog?.role === "admin";
  const supported = query.data?.supported === true;
  const checkingOwner =
    project.role === "owner" && !query.data && query.loading && !lost;
  const legacy = Boolean(catalog && !catalog.rolePolicies) && !converted;
  const dirty =
    !converted &&
    Boolean(
      record &&
      (record.submission ||
        JSON.stringify(record.draft) !== JSON.stringify(record.baseline)),
    );
  const lockedValues =
    phase === "saving" ||
    phase === "checking" ||
    phase === "loading-latest" ||
    Boolean(record?.needsReview) ||
    Boolean(record?.submission) ||
    Boolean(conflict);
  const online = state.sync?.online !== false;
  const reviewBlocked = dirty || !online;
  const authority = useRef(owner);
  authority.current = owner;
  const [verifiedMissing, setVerifiedMissing] = useState(false);
  useEffect(() => {
    if (wasOwner.current && query.error.includes("403:")) setLost(true);
  }, [query.error]);
  const applyResult = (result: SaveResult) => {
    if (query.data)
      query.confirm({
        ...query.data,
        catalog: {
          ...query.data.catalog,
          rolePolicies: result.policies,
          policyRevision: result.policyRevision,
        },
      });
    setRecord({
      baseline: result.policies,
      draft: result.policies,
      revision: result.policyRevision,
    });
    permissionDrafts.delete(scope);
    setPhase("saved");
    setError("");
    setMigration(null);
    setAck(false);
    setConflict(null);
  };
  async function reconcile(
    submission: PolicySubmission,
    recordSave: () => void,
  ): Promise<true | string> {
    setPhase("checking");
    try {
      const result = await call<SaveResult & { status: string }>(
        "policy-operation",
        { operationId: submission.operationId },
      );
      if (!active.current || !authority.current)
        return "Your editing access changed. Your draft is kept for review.";
      if (result.status === "committed") {
        recordSave();
        applyResult(result);
        return true;
      }
      setPhase("retry");
      setVerifiedMissing(true);
      const message =
        "The service has no confirmed result. Retry the original save to complete it safely.";
      setError(message);
      return message;
    } catch (error) {
      const message = `Couldn’t confirm the save. Check again before retrying. ${String(error)}`;
      if (active.current) {
        if (String(error).includes("403:")) setLost(true);
        setPhase("retry");
        setError(message);
      }
      return message;
    }
  }
  async function convertedElsewhere(cause: unknown, message: string) {
    if (
      serviceStatus(cause) !== 422 ||
      !(await query.refresh())?.catalog.knowledgeRoles
    )
      return false;
    if (active.current) setNotice(message);
    return true;
  }
  async function loadLatest() {
    setPhase("loading-latest");
    setError("");
    try {
      const latest = await call<{
        policies: RolePolicies | null;
        policyRevision: number;
      }>("role-policy");
      if (!active.current) return;
      if (!latest.policies) {
        setMigration(null);
        setAck(false);
        throw new Error(
          "The service has no current role policy. Review access changes again.",
        );
      }
      setConflict({
        latest: { ...latest, policies: latest.policies, operationId: "" },
        choices: {},
      });
    } catch (error) {
      if (active.current) {
        if (String(error).includes("403:")) setLost(true);
        setError(
          `Couldn’t load the latest permissions. Your draft is kept. ${String(error)}`,
        );
      }
    } finally {
      if (active.current) setPhase("failed");
    }
  }
  async function save(): Promise<true | string> {
    if (!dirty && !legacy) return true;
    if (
      locked.current ||
      !record ||
      !owner ||
      !supported ||
      !online ||
      conflict ||
      record.needsReview
    )
      return record?.needsReview
        ? "Review the latest permissions before saving. Stay on this page to load them again."
        : "Permissions cannot be saved right now. Check your connection and editing access.";
    if (legacy && !record.submission && (!migration || !ack)) {
      setMigrationOpen(true);
      return "Review the access changes before saving.";
    }
    const recordSave = startSettingsSave();
    locked.current = true;
    if (record.submission && !verifiedMissing) {
      try {
        return await reconcile(record.submission, recordSave);
      } finally {
        locked.current = false;
      }
    }
    setVerifiedMissing(false);
    setError("");
    const submission = record.submission ?? {
      operationId: createRequestId(),
      expectedPolicyRevision: record.revision,
      policies: copyPolicies(record.draft),
      ...(migration ? { migrationHash: migration.migrationHash } : {}),
    };
    setRecord({ ...record, submission });
    setPhase("saving");
    try {
      const result = await call<SaveResult>("save-role-policy", {
        ...submission,
      });
      recordSave();
      if (!active.current || !authority.current)
        return "Your editing access changed. Your draft is kept for review.";
      applyResult(result);
      return true;
    } catch (error) {
      if (!active.current) return String(error);
      const message = String(error);
      if (message.includes("403:")) {
        setLost(true);
        setError("Your editing access changed. Your draft is kept for review.");
        setPhase("failed");
        return "Your editing access changed. Your draft is kept for review.";
      }
      if (message.includes("409:")) {
        setRecord({ ...record, submission: undefined, needsReview: true });
        await loadLatest();
        return "Permissions changed. Stay on this page to review the latest values before saving.";
      }
      if (/(?:400|422):/.test(message)) {
        setRecord({ ...record, submission: undefined });
        setPhase("failed");
        const unsaved =
          "This project now uses knowledge roles. Your permission changes weren’t saved.";
        if (await convertedElsewhere(error, unsaved)) return unsaved;
        setError(message);
        return message;
      }
      return await reconcile(submission, recordSave);
    } finally {
      locked.current = false;
    }
  }
  useImperativeHandle(ref, () => ({
    dirty,
    pendingSave: !converted && Boolean(record?.submission),
    draftText: () => JSON.stringify(record?.draft ?? {}, null, 2),
    save,
    discard: () => {
      if (record && !record.submission) {
        setRecord({
          ...record,
          draft: record.baseline,
          needsReview: undefined,
        });
        setConflict(null);
        permissionDrafts.delete(scope);
      }
      setError("");
    },
  }));
  async function reviewMigration() {
    if (locked.current || record?.submission) return;
    locked.current = true;
    setError("");
    try {
      const preview = await call<Migration>("migration-preview");
      if (active.current) {
        setMigration(preview);
        setRecord({
          baseline: preview.proposed,
          draft: preview.proposed,
          revision: preview.policyRevision,
        });
        setAck(false);
        setMigrationOpen(true);
      }
    } catch (error) {
      if (
        active.current &&
        !(await convertedElsewhere(
          error,
          "This project now uses knowledge roles.",
        )) &&
        active.current
      )
        setError(String(error));
    } finally {
      locked.current = false;
    }
  }
  async function reviewRoles() {
    if (locked.current) return;
    locked.current = true;
    setLoadingReview(true);
    setError("");
    setNotice("");
    try {
      const preview = await call<KnowledgeRolesPreview>(
        "knowledge-roles-preview",
      );
      if (active.current) setRoleReview(preview);
    } catch (cause) {
      if (!active.current) return;
      const status = serviceStatus(cause);
      if (status === 403 || status === 409) heading.current?.focus();
      if (status === 403) setLost(true);
      else if (status === 409) {
        setNotice("This project now uses knowledge roles.");
        void query.refresh();
      } else setError(`Couldn’t load the roles to review. ${String(cause)}`);
    } finally {
      locked.current = false;
      if (active.current) setLoadingReview(false);
    }
  }
  async function changeRole(userId: string, knowledgeRole: KnowledgeRole) {
    const data = query.data;
    if (locked.current || !data) return;
    locked.current = true;
    setRoleBusy(userId);
    setError("");
    setNotice("");
    try {
      const result = await call<KnowledgeRoleChange>("knowledge-role", {
        userId,
        knowledgeRole,
        expectedPolicyRevision: data.catalog.policyRevision,
      });
      if (!active.current) return;
      query.confirm({
        ...data,
        catalog: {
          ...data.catalog,
          policyRevision: result.policyRevision,
          members: data.catalog.members.map((member) =>
            member.id === result.userId
              ? { ...member, knowledgeRole: result.knowledgeRole }
              : member,
          ),
        },
      });
      setNotice(
        `${memberLabel(userId, null, data.catalog.members)} is now a ${result.knowledgeRole}.`,
      );
    } catch (cause) {
      if (!active.current) return;
      const status = serviceStatus(cause);
      if (status === 409) {
        const latest = await query.refresh();
        if (active.current)
          setError(
            latest
              ? "Members or permissions changed. The latest roles are shown."
              : "Members or permissions changed.",
          );
        return;
      }
      setError(
        status === 400 || status === 403 || status === 422
          ? serviceMessage(cause)
          : `Couldn’t change the role. ${String(cause)}`,
      );
      if (status === 403) await query.refresh();
    } finally {
      locked.current = false;
      if (active.current) setRoleBusy("");
    }
  }
  function showConversion({ roles, policyRevision }: KnowledgeRolesConversion) {
    const data = query.data;
    if (!data) return;
    const chosen = new Map(
      roles.map((seat) => [seat.userId, seat.knowledgeRole]),
    );
    query.confirm({
      ...data,
      catalog: {
        ...data.catalog,
        knowledgeRoles: true,
        knowledgeRole: "contributor",
        policyRevision,
        members: data.catalog.members.map((member) => ({
          ...member,
          knowledgeRole:
            member.role === "owner"
              ? "contributor"
              : (chosen.get(member.id) ?? "consumer"),
        })),
      },
    });
  }
  const retiredResources = new Set(
    catalog?.envSets?.map((set) => set.resourceId),
  );
  const restrictedRules =
    catalog?.resourceRules?.filter(
      (rule) => !retiredResources.has(rule.resourceId),
    ) ?? [];
  function restrictedItem(resourceId: string) {
    const resource = state.resources.find(
      (item) => item.projectId === projectId && item.resourceId === resourceId,
    );
    const source = project.sources?.find(
      (item) => item.id === (resource?.sourceId ?? resourceId),
    );
    return {
      resource,
      source,
      title: resource
        ? resourceDisplayTitle(
            resource.title || resource.logicalPath || "Untitled content",
            source?.path ?? project.path,
          )
        : source?.name || "Content unavailable",
    };
  }
  const comparison =
    record && conflict
      ? policyComparison(
          record.baseline,
          record.draft,
          conflict.latest.policies,
        )
      : [];
  const showRoleTables = !converted && (!legacy || Boolean(migration));
  return (
    <>
      <SettingsHeading
        headingRef={heading}
        title="Permissions"
        description={
          converted
            ? "Contributors can publish to the team. Consumers read, and post in the Inbox."
            : showRoleTables
              ? "Readers can use shared memories. Contributors can also add and update them."
              : undefined
        }
        action={
          !converted &&
          (checkingOwner ||
            (owner && supported && (!legacy || record?.submission))) && (
            <Button
              variant={rolesOffered ? "secondary" : "primary"}
              disabled={
                checkingOwner ||
                !owner ||
                !dirty ||
                !online ||
                phase === "saving" ||
                phase === "checking" ||
                phase === "loading-latest" ||
                Boolean(record?.needsReview) ||
                Boolean(conflict)
              }
              onClick={() => void save()}
            >
              {(phase === "saving" || phase === "checking") && (
                <ActivityIndicator />
              )}
              {phase === "saving"
                ? "Saving…"
                : phase === "checking"
                  ? "Checking…"
                  : record?.submission
                    ? verifiedMissing
                      ? "Retry save"
                      : "Check save"
                    : "Save changes"}
            </Button>
          )
        }
      />
      <div className="settings-page-status" role="status">
        {lost && !converted && <p>{readOnlyNotice}</p>}
        {pageNotice && <p>{pageNotice}</p>}
      </div>
      {rolesOffered && (
        <div className="settings-notice">
          <p>
            {owner
              ? "Current permissions still apply. Review roles to choose who can publish to the team."
              : "Current permissions still apply until the Owner reviews roles."}
          </p>
          {owner && dirty && (
            <p>Save or discard your changes before you review roles.</p>
          )}
          {owner && !online && (
            <p>You’re offline. Reconnect to review roles.</p>
          )}
          {owner && (
            <Button
              variant="primary"
              disabled={reviewBlocked}
              aria-disabled={loadingReview || undefined}
              onClick={() => void reviewRoles()}
            >
              {loadingReview && <ActivityIndicator />}
              Review roles
            </Button>
          )}
        </div>
      )}
      {query.data && !supported && !converted && (
        <p role="status">
          This service needs an update to support role policies and atomic
          saving. Existing access rules remain active.
        </p>
      )}
      {legacy && supported && !rolesOffered && (
        <div className="settings-notice">
          <p>
            Existing access rules are still active. The Owner must review the
            access diff before moving to role policies.
          </p>
          {owner && (
            <Button
              disabled={Boolean(record?.submission)}
              onClick={() => void reviewMigration()}
            >
              Review access changes
            </Button>
          )}
        </div>
      )}
      {showRoleTables && (
        <RoleTables
          policies={record?.draft ?? query.data?.catalog.rolePolicies ?? null}
          editable={
            project.role === "owner" && (!query.data || (owner && supported))
          }
          locked={lockedValues || legacy}
          pending={!query.data && query.loading}
          scope={scope}
          unavailable={!query.data && !!query.error}
          onChange={(draft) => {
            if (record) {
              setRecord({ ...record, draft, submission: undefined });
              setPhase("idle");
              setError("");
            }
          }}
        />
      )}
      {converted && !(query.error && !query.data) && (
        <LoadingRegion
          id={`settings-knowledge-roles:${projectId}`}
          label="Loading roles…"
          data={catalog?.members ?? null}
          sample={sampleMembers}
          loading={!catalog && query.loading}
        >
          {(members) => (
            <KnowledgeRoleSeats
              members={members}
              user={user}
              userEmail={state.accountProfile?.email}
              owner={rolesOwner}
              admin={rolesAdmin}
              disabled={!catalog || !online}
              busy={roleBusy}
              onChange={(userId, role) => void changeRole(userId, role)}
            />
          )}
        </LoadingRegion>
      )}
      {converted && !online && (rolesOwner || rolesAdmin) && (
        <p role="status">You’re offline. Reconnect to change roles.</p>
      )}
      {!query.data && query.error && (
        <p role="alert">
          {query.error}{" "}
          <Button onClick={() => void query.refresh()}>Retry</Button>
        </p>
      )}
      {query.extended && (
        <p>Still loading permissions. You can use the other settings.</p>
      )}
      {query.error && query.data && (
        <p role="alert">
          Couldn’t refresh permissions.{" "}
          <Button onClick={() => void query.refresh()}>Retry</Button>
        </p>
      )}
      {!online && dirty && (
        <p role="status">
          You’re offline. Your draft is kept. Reconnect, then save manually.
        </p>
      )}
      {error && <p role="alert">{error}</p>}
      {record?.needsReview && !conflict && owner && (
        <Button
          disabled={!online || phase === "loading-latest"}
          onClick={() => void loadLatest()}
        >
          {phase === "loading-latest"
            ? "Loading latest permissions…"
            : "Retry loading latest"}
        </Button>
      )}
      {phase === "saved" && <p role="status">Permissions saved.</p>}
      {record?.submission && phase === "retry" && owner && (
        <Button
          disabled={!online}
          onClick={() => {
            if (!locked.current) {
              locked.current = true;
              void reconcile(record.submission!, startSettingsSave()).finally(
                () => {
                  locked.current = false;
                },
              );
            }
          }}
        >
          Check save outcome
        </Button>
      )}
      {query.data?.oneSpace && (
        <SettingsPrivateSaving
          project={project}
          owner={owner}
          online={online}
        />
      )}
      {restrictedRules.length > 0 && (
        <details className="settings-restrictions">
          <summary>
            Retained file and source restrictions ({restrictedRules.length})
          </summary>
          <p>
            Category access is an upper limit. These existing restrictions
            continue to apply to the people listed.
          </p>
          <ul>
            {restrictedRules.map((rule) => {
              const { resource, source, title } = restrictedItem(
                rule.resourceId,
              );
              return (
                <li key={`${rule.resourceId}:${rule.userId}`}>
                  <div className="settings-restriction-content">
                    <strong>{title}</strong>
                    <span>
                      {resource
                        ? [source?.name, resource.logicalPath]
                            .filter(Boolean)
                            .join(" · ")
                        : source
                          ? "Source folder"
                          : "Name unavailable on this Mac"}
                    </span>
                    <span className="settings-restriction-id">
                      ID: {rule.resourceId}
                    </span>
                  </div>
                  <div className="settings-restriction-person">
                    <span>
                      {memberLabel(
                        rule.userId,
                        user,
                        query.data?.catalog.members,
                      )}
                    </span>
                    <span>{existingAccessNames[rule.rule.mode]}</span>
                  </div>
                </li>
              );
            })}
          </ul>
        </details>
      )}
      {roleReview && (
        <ReviewRoles
          preview={roleReview}
          call={call}
          user={user}
          members={catalog?.members}
          itemName={(resourceId) =>
            retiredResources.has(resourceId)
              ? undefined
              : restrictedItem(resourceId).title
          }
          online={online}
          onClose={() => setRoleReview(null)}
          onCloseAutoFocus={(event) => {
            const outcome = outcomeOnceReviewCloses.current;
            outcomeOnceReviewCloses.current = null;
            if (outcome && "lost" in outcome) setLost(true);
            else if (outcome) setNotice(outcome.notice);
            if (!focusHeading.current && !reviewBlocked) return;
            focusHeading.current = false;
            event.preventDefault();
            heading.current?.focus();
          }}
          onChanged={() => void query.refresh()}
          onConverted={(conversion, conversionNotice) => {
            focusHeading.current = true;
            setRoleReview(null);
            setRecord(null);
            permissionDrafts.delete(scope);
            if (conversion) showConversion(conversion);
            outcomeOnceReviewCloses.current = {
              notice:
                conversionNotice ?? "This project now uses knowledge roles.",
            };
            void query.refresh();
          }}
          onLost={() => {
            focusHeading.current = true;
            setRoleReview(null);
            outcomeOnceReviewCloses.current = { lost: true };
          }}
        />
      )}
      {migrationOpen && migration && (
        <Modal
          title="Review role migration"
          size="wide"
          className="settings-migration settings-migration--permissions"
          onClose={() => setMigrationOpen(false)}
          footer={
            <>
              <Button size="sm" onClick={() => setMigrationOpen(false)}>
                Stay
              </Button>
              <Button
                size="sm"
                variant="primary"
                disabled={!ack || phase === "saving"}
                onClick={() => {
                  setMigrationOpen(false);
                  void save();
                }}
              >
                Confirm migration
              </Button>
            </>
          }
        >
          <DesktopUsageScreen screen="permissions_preview_viewed" />
          <div
            className="settings-migration-body"
            role="region"
            aria-label="Migration comparison"
            tabIndex={0}
          >
            <p>
              People keep their current roles. Personal category exceptions will
              be replaced by role permissions. Project instructions and Memories
              will use the same permission. Changed permissions are highlighted.
            </p>
            <table>
              <thead>
                <tr>
                  <th>Person and category</th>
                  <th>Current permissions</th>
                  <th>After migration</th>
                </tr>
              </thead>
              <tbody>
                {migration.previous.members
                  .filter((member) => member.role !== "owner")
                  .flatMap((member) =>
                    (["instructions", ...categories] as const).map(
                      (category) => {
                        const rule = migration.previous.project.governed
                          ? (migration.previous.memberRules.find(
                              (rule) =>
                                rule.user_id === member.user_id &&
                                rule.class === category,
                            )?.rule ??
                            migration.previous.project.policy?.[category] ??
                            defaultProjectRules[category])
                          : defaultProjectRules[category];
                        const key =
                          category === "instructions" ? "memory" : category;
                        const role =
                          member.role === "admin" ? "admin" : "member";
                        const access = migration.proposed[role][key];
                        const after = roleAccess[access];
                        return (
                          <tr key={`${member.user_id}:${category}`}>
                            <td>
                              <span className="settings-migration-line">
                                {memberLabel(
                                  member.user_id,
                                  user,
                                  query.data?.catalog.members,
                                )}
                              </span>
                              <span className="settings-migration-line">
                                {category === "instructions"
                                  ? "Project instructions"
                                  : categoryNames[category]}
                              </span>
                              <span className="settings-migration-line">
                                {role === "admin" ? "Admin" : "Member"}
                              </span>
                            </td>
                            <td>
                              <span className="settings-migration-line">
                                Existing items: {existingAccessNames[rule.mode]}
                              </span>
                              <span className="settings-migration-line">
                                New items: {newItemNames[rule.create]}
                              </span>
                            </td>
                            <td>
                              <span
                                className="settings-migration-line"
                                data-changed={
                                  access === "add" ||
                                  rule.mode !== after.mode ||
                                  undefined
                                }
                              >
                                Existing items:{" "}
                                {access === "add"
                                  ? "Read own items only"
                                  : existingAccessNames[after.mode]}
                              </span>
                              <span
                                className="settings-migration-line"
                                data-changed={
                                  rule.create !== after.create || undefined
                                }
                              >
                                New items: {newItemNames[after.create]}
                              </span>
                            </td>
                          </tr>
                        );
                      },
                    ),
                  )}
              </tbody>
            </table>
            <p>
              {migration.previous.resourceRules.length} file/source rules and{" "}
              {migration.previous.pending.length} pending reviews are retained.
              Restricted files and sources can further limit the access shown
              above. Private drafts, local files and queued changes are
              retained. Queued writes are checked again by the service.
            </p>
            <p>
              Suggesting sends changes for approval. Publishing applies changes
              directly. Existing session and plan authorship protections still
              apply.
            </p>
          </div>
          <label className="settings-check settings-migration-ack">
            <input
              type="checkbox"
              checked={ack}
              onChange={(event) => setAck(event.target.checked)}
            />
            I reviewed the access changes for every current Admin and Member.
          </label>
        </Modal>
      )}
      {conflict && record && (
        <Modal
          title="Review latest permissions"
          size="wide"
          className="settings-migration settings-migration--permissions"
          onClose={() => setConflict(null)}
          footer={
            <>
              <Button size="sm" onClick={() => setConflict(null)}>
                Stay
              </Button>
              <Button
                size="sm"
                variant="primary"
                disabled={comparison.some(
                  (cell) =>
                    cell.conflict &&
                    !conflict.choices[`${cell.role}:${cell.category}`],
                )}
                onClick={() => {
                  const draft = copyPolicies(conflict.latest.policies);
                  for (const cell of comparison)
                    if (
                      cell.edited &&
                      (!cell.conflict ||
                        conflict.choices[`${cell.role}:${cell.category}`] ===
                          "draft")
                    )
                      draft[cell.role][cell.category] = cell.draft;
                  setRecord({
                    baseline: conflict.latest.policies,
                    draft,
                    revision: conflict.latest.policyRevision,
                  });
                  setConflict(null);
                  setPhase("idle");
                  setError("");
                }}
              >
                Use reviewed values
              </Button>
            </>
          }
        >
          <div
            className="settings-migration-body"
            role="region"
            aria-label="Permission comparison"
            tabIndex={0}
          >
            <p>
              Your draft is kept. Unedited values follow the latest policy.
              Choose which value to keep for each conflict.
            </p>
            <table>
              <thead>
                <tr>
                  <th>Category</th>
                  <th>Before</th>
                  <th>Your draft</th>
                  <th>Latest</th>
                  <th>Resolution</th>
                </tr>
              </thead>
              <tbody>
                {comparison.map((cell) => (
                  <tr key={`${cell.role}:${cell.category}`}>
                    <td>
                      {cell.role} / {categoryNames[cell.category]}
                    </td>
                    <td>{accessLabel(cell.before, cell.category)}</td>
                    <td>{accessLabel(cell.draft, cell.category)}</td>
                    <td>{accessLabel(cell.latest, cell.category)}</td>
                    <td>
                      {cell.conflict ? (
                        <PermissionSelect
                          label={`Resolve ${cell.role} ${categoryNames[cell.category]}`}
                          value={
                            conflict.choices[`${cell.role}:${cell.category}`] ??
                            ""
                          }
                          placeholder="Choose"
                          options={[
                            { value: "draft", label: "Keep my edit" },
                            { value: "latest", label: "Use latest" },
                          ]}
                          onChange={(value) =>
                            setConflict({
                              ...conflict,
                              choices: {
                                ...conflict.choices,
                                [`${cell.role}:${cell.category}`]: value,
                              },
                            })
                          }
                        />
                      ) : cell.edited ? (
                        "Keep my edit"
                      ) : (
                        "Use latest"
                      )}
                    </td>
                  </tr>
                ))}
              </tbody>
            </table>
          </div>
        </Modal>
      )}
    </>
  );
});
