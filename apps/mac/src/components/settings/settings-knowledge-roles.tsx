import { LockIcon } from "lucide-react";
import { useRef, useState } from "react";
import { visibleRequest } from "../../lib/features.js";
import { createRequestId } from "../../lib/request-id.js";
import type { KnowledgeRole, ProjectMember } from "../../types.js";
import { knowledgeRoleNames } from "../access/knowledge-roles.js";
import { PermissionSelect } from "../access/permission-select.js";
import {
  memberLabel,
  type ProjectCall,
} from "../access/project-permissions.js";
import { serviceMessage, serviceStatus } from "../sync/sync-issues.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import {
  differingRolesNotice,
  mergeChoices,
  seatNotes,
  seatReason,
  type KnowledgeRolesConversion,
  type KnowledgeRolesPreview,
} from "./knowledge-roles-model.js";
import {
  existingAccessNames,
  readOnlyNotice,
} from "./settings-permission-model.js";
import { MemberIdentity } from "./member-identity.js";
import { roleName } from "./settings-members.js";

const roleOptions = (["contributor", "consumer"] as const).map((value) => ({
  value,
  label: knowledgeRoleNames[value],
}));
const plain = (error: unknown) => String(error).replace(/^Error:\s*/, "");
const seatOrder = ["owner", "admin", "member"];

export function ReviewRoles({
  preview: initial,
  call,
  user,
  members,
  itemName,
  online,
  onClose,
  onCloseAutoFocus,
  onChanged,
  onConverted,
  onLost,
}: {
  preview: KnowledgeRolesPreview;
  call: ProjectCall;
  user: string | null;
  members?: ProjectMember[];
  itemName: (resourceId: string) => string | undefined;
  online: boolean;
  onClose: () => void;
  onCloseAutoFocus: (event: Event) => void;
  onChanged: () => void;
  onConverted: (
    conversion?: KnowledgeRolesConversion,
    conversionNotice?: string,
  ) => void;
  onLost: () => void;
}) {
  const [preview, setPreview] = useState(initial);
  const accessRequests = preview.accessRequests.filter(visibleRequest);
  const resourceRules = preview.resourceRules.flatMap((rule) => {
    const title = itemName(rule.resourceId);
    return title === undefined ? [] : [{ ...rule, title }];
  });
  const [choices, setChoices] = useState(
    () =>
      Object.fromEntries(
        initial.seats.map((seat) => [seat.userId, seat.proposed]),
      ) as Record<string, KnowledgeRole>,
  );
  const [ack, setAck] = useState(false),
    [busy, setBusy] = useState(false),
    [error, setError] = useState(""),
    [changed, setChanged] = useState(false),
    [choicesLocked, setChoicesLocked] = useState(false);
  const inFlight = useRef(false);
  const operation = useRef<{ id: string; choices: string } | null>(null);
  const unansweredOperations = useRef<string[]>([]);
  const name = (id: string) => memberLabel(id, user, members);
  const check = (operationId: string) =>
    call<KnowledgeRolesConversion & { status: string }>("policy-operation", {
      operationId,
    });
  async function convertedAlready() {
    let unchecked = false;
    for (const operationId of unansweredOperations.current) {
      let answer: KnowledgeRolesConversion & { status: string };
      try {
        answer = await check(operationId);
      } catch (failure) {
        const noLongerOwner = serviceStatus(failure) === 403;
        if (noLongerOwner) {
          onConverted(
            undefined,
            `This project now uses knowledge roles. ${readOnlyNotice}`,
          );
          return;
        }
        unchecked = true;
        continue;
      }
      if (answer.status === "committed") {
        const differing = answer.roles
          .filter((seat) => choices[seat.userId] !== seat.knowledgeRole)
          .map((seat) => name(seat.userId));
        onConverted(
          answer,
          differing.length ? differingRolesNotice(differing) : undefined,
        );
        return;
      }
    }
    onConverted(
      undefined,
      unchecked
        ? "This project now uses knowledge roles, but Thencee couldn’t confirm which of your choices were applied. Check each person’s role."
        : undefined,
    );
  }
  async function reviewAgain() {
    onChanged();
    try {
      const latest = await call<KnowledgeRolesPreview>(
        "knowledge-roles-preview",
      );
      setChoices(mergeChoices(preview, choices, latest));
      setPreview(latest);
      setAck(false);
      setChanged(true);
      setChoicesLocked(false);
    } catch (reload) {
      const status = serviceStatus(reload);
      if (status === 409) await convertedAlready();
      else if (status === 403) onLost();
      else
        setError(
          `Members or permissions changed. Couldn’t load the latest roles. ${plain(reload)}`,
        );
    }
  }
  async function committed(operationId: string) {
    setChoicesLocked(true);
    try {
      const { status, ...conversion } = await check(operationId);
      if (status === "committed") onConverted(conversion);
      else {
        setChoicesLocked(false);
        setError(
          "The service has no record of these roles. Confirm roles again to finish.",
        );
      }
    } catch (failed) {
      if (serviceStatus(failed) === 403) onLost();
      else
        setError(
          "Couldn’t check whether the roles were confirmed, so the choices stay as they were sent. Check your connection, then confirm roles again.",
        );
    }
  }
  async function confirm() {
    if (inFlight.current) return;
    inFlight.current = true;
    setBusy(true);
    setError("");
    const request = {
      expectedPolicyRevision: preview.policyRevision,
      conversionHash: preview.conversionHash,
      roles: preview.seats.map((seat) => ({
        userId: seat.userId,
        knowledgeRole: choices[seat.userId] ?? seat.proposed,
      })),
    };
    const sent = JSON.stringify(request);
    if (operation.current?.choices !== sent)
      operation.current = { id: createRequestId(), choices: sent };
    const operationId = operation.current.id;
    try {
      const conversion = await call<KnowledgeRolesConversion>(
        "knowledge-roles-confirm",
        { ...request, operationId },
      );
      onConverted(conversion);
    } catch (cause) {
      const status = serviceStatus(cause);
      if (status === 403) onLost();
      else if (status === 409) await reviewAgain();
      else if (status === 400 || status === 422) {
        setChoicesLocked(false);
        setError(serviceMessage(cause));
      } else {
        if (!unansweredOperations.current.includes(operationId))
          unansweredOperations.current.push(operationId);
        await committed(operationId);
      }
    } finally {
      inFlight.current = false;
      setBusy(false);
    }
  }
  return (
    <Modal
      title="Review roles"
      size="wide"
      className="settings-migration settings-roles-review"
      closeDisabled={busy}
      error={
        error ||
        (changed
          ? "Members or permissions changed. Your choices are kept. Review the roles again, then confirm."
          : "")
      }
      fullWidthError
      onClose={() => {
        if (!inFlight.current) onClose();
      }}
      onCloseAutoFocus={onCloseAutoFocus}
      footer={
        <>
          {!online && (
            <p className="review-footer-note" role="status">
              You’re offline. Reconnect to confirm roles.
            </p>
          )}
          <Button size="sm" disabled={busy} onClick={onClose}>
            Stay
          </Button>
          <Button
            size="sm"
            variant="primary"
            disabled={!ack || busy || !online}
            onClick={() => void confirm()}
          >
            {busy && <ActivityIndicator />}
            {busy ? "Confirming…" : "Confirm roles"}
          </Button>
        </>
      }
    >
      <p>
        Contributors publish to the team. Consumers read, and post and reply in
        the Inbox. Everyone keeps the sharing choices on their Mac.
      </p>
      <p>
        Both roles read every category, so read restrictions on categories end.
        Rules on single items still apply.
      </p>
      {preview.seats.length ? (
        <table>
          <thead>
            <tr>
              <th>Person</th>
              <th>Current access</th>
              <th>Role</th>
            </tr>
          </thead>
          <tbody>
            {preview.seats.map((seat) => {
              const role = choices[seat.userId] ?? seat.proposed;
              const narrowedItems = seat.narrowedItems.filter(
                (resourceId) => itemName(resourceId) !== undefined,
              );
              const notes = seatNotes({ ...seat, narrowedItems }, role);
              return (
                <tr key={seat.userId}>
                  <td>
                    <span className="settings-migration-line">
                      {name(seat.userId)}
                    </span>
                    <span className="settings-migration-line">
                      {roleName(seat.role)}
                    </span>
                  </td>
                  <td>
                    <span className="settings-migration-line">
                      {seatReason(seat)}
                    </span>
                    {notes.map((note) => (
                      <span
                        key={note}
                        className="settings-migration-line"
                        data-changed
                      >
                        {note}
                      </span>
                    ))}
                  </td>
                  <td>
                    <PermissionSelect
                      label={`Role for ${name(seat.userId)}`}
                      value={role}
                      valueLabel={knowledgeRoleNames[role]}
                      options={roleOptions}
                      disabled={busy || choicesLocked}
                      onChange={(value) =>
                        setChoices({ ...choices, [seat.userId]: value })
                      }
                    />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      ) : (
        <p>
          No Admins or Members yet. You’ll choose each person’s role when you
          invite them.
        </p>
      )}
      {preview.pendingInvites.length > 0 && (
        <section aria-label="Pending invites">
          <h3>Pending invites</h3>
          <ul>
            {preview.pendingInvites.map((invite) => (
              <li key={`${invite.email ?? "link"}:${invite.expiresAt}`}>
                {invite.email ?? "Invite link"} · Joins as{" "}
                {invite.knowledgeRole === "contributor"
                  ? "a contributor"
                  : "a consumer"}
              </li>
            ))}
          </ul>
          {preview.pendingInvites.some((invite) => !invite.knowledgeRole) && (
            <p>
              Invites sent without a role join as consumers. You can change
              their role after they join.
            </p>
          )}
        </section>
      )}
      {accessRequests.length > 0 && (
        <section aria-label="Pending access requests">
          <h3>Pending access requests</h3>
          <ul>
            {accessRequests.map((request) => (
              <li key={request.id}>
                {name(request.author)} · {request.title}
              </li>
            ))}
          </ul>
          <p>These requests close. Roles decide who can publish.</p>
        </section>
      )}
      {resourceRules.length > 0 && (
        <section aria-label="Rules on items">
          <h3>Rules on items</h3>
          <ul>
            {resourceRules.map((rule) => (
              <li key={`${rule.resourceId}:${rule.userId}`}>
                {name(rule.userId)} · {rule.title} ·{" "}
                {existingAccessNames[rule.rule.mode]}
              </li>
            ))}
          </ul>
          <p>These rules stay, and can still lower access to each item.</p>
        </section>
      )}
      <label className="settings-check settings-migration-ack">
        <input
          type="checkbox"
          checked={ack}
          disabled={busy}
          onChange={(event) => setAck(event.target.checked)}
        />
        I reviewed the roles for every current Admin and Member.
      </label>
    </Modal>
  );
}

export function KnowledgeRoleSeats({
  members,
  user,
  userEmail,
  owner,
  admin,
  disabled,
  busy,
  onChange,
}: {
  members: ProjectMember[];
  user: string | null;
  userEmail?: string;
  owner: boolean;
  admin: boolean;
  disabled: boolean;
  busy: string;
  onChange: (userId: string, role: KnowledgeRole) => void;
}) {
  return (
    <ul className="settings-group settings-member-list" aria-label="Roles">
      {[...members]
        .sort((a, b) => seatOrder.indexOf(a.role) - seatOrder.indexOf(b.role))
        .map((member) => {
          const role: KnowledgeRole =
            member.role === "owner"
              ? "contributor"
              : (member.knowledgeRole ?? "consumer");
          const editable =
            member.role !== "owner" &&
            (owner || (admin && member.role === "member"));
          return (
            <li key={member.id} className="settings-member-row">
              <MemberIdentity
                member={member}
                user={user}
                userEmail={userEmail}
              />
              {busy === member.id && <ActivityIndicator />}
              <div className="settings-member-controls">
                <span className="settings-seat-role">
                  {roleName(member.role)}
                </span>
                <span className="settings-seat-knowledge-role">
                  {member.role === "owner" ? (
                    <span className="settings-fixed-access">
                      {knowledgeRoleNames.contributor}
                      <LockIcon size={14} aria-hidden="true" />
                    </span>
                  ) : editable ? (
                    <PermissionSelect
                      label={`Role for ${memberLabel(member.id, null, members)}`}
                      value={role}
                      valueLabel={knowledgeRoleNames[role]}
                      options={roleOptions}
                      disabled={disabled || Boolean(busy)}
                      onChange={(value) => {
                        if (value !== role) onChange(member.id, value);
                      }}
                    />
                  ) : (
                    <span className="settings-readonly-access">
                      {knowledgeRoleNames[role]}
                    </span>
                  )}
                </span>
              </div>
            </li>
          );
        })}
    </ul>
  );
}
