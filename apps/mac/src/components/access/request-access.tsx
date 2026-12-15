import { createRequestId } from "../../lib/request-id.js";
import React, { useEffect, useState } from "react";
import type { AccessMode, Resource } from "@portable/protocol";
import type { Project, Snapshot } from "../../types.js";
import { Button } from "../ui/button.js";
import { PermissionSelect } from "./permission-select.js";
import { consumerNotice } from "./knowledge-roles.js";
import { Modal } from "../ui/modal.js";
import {
  governanceCall,
  permissionSections,
  type GovernanceCatalog,
} from "./project-permissions.js";

export interface RequestAccessProps {
  project: Project;
  kind: Resource["kind"];
  state: Snapshot;
  onRefresh: () => Promise<void>;
  className?: string;
  renderInDialog?: (
    request: React.ReactNode,
    busy: boolean,
  ) => React.ReactElement;
}

export function RequestAccess({
  project,
  kind,
  state,
  onRefresh,
  className,
  renderInDialog,
}: RequestAccessProps) {
  const { id: projectId, governed, role, policyRevision } = project;
  const usesRolePolicies = Boolean(project.rolePolicies);
  const [permissions, setPermissions] = useState<{
    modes: AccessMode[];
    roleBased: boolean;
    consumer: boolean;
  } | null>(null);
  const [open, setOpen] = useState(false);
  const [mode, setMode] = useState<"read" | "suggest" | "publish">();
  const [requestId, setRequestId] = useState(() => createRequestId());
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState("");
  const [submittedId, setSubmittedId] = useState<string | null>(null);
  const submitted = state.reviewRequests?.find(
    (request) => request.id === submittedId,
  );
  const sent = Boolean(
    submittedId && (!submitted || submitted.status === "pending"),
  );
  const category = permissionSections.find((section) => section.id === kind)!;
  const pending = (state.reviewRequests ?? []).some(
    (request) =>
      request.projectId === project.id &&
      request.author === state.user &&
      request.type === "access" &&
      request.status === "pending" &&
      request.requestedClass === kind,
  );
  useEffect(() => {
    if (!governed || role === "owner") return;
    let active = true;
    let retryTimer: number | undefined;
    const load = async () => {
      try {
        const catalog = await governanceCall<GovernanceCatalog>("catalog", {
          projectId,
        });
        if (active)
          setPermissions({
            modes: category.classes.map((key) => catalog.access[key].mode),
            roleBased: Boolean(catalog.rolePolicies),
            consumer: catalog.knowledgeRole === "consumer",
          });
      } catch {
        if (!active) return;
        if (usesRolePolicies) {
          retryTimer = window.setTimeout(() => void load(), 5000);
          return;
        }
        setPermissions(
          (current) =>
            current ?? { modes: ["hidden"], roleBased: false, consumer: false },
        );
      }
    };
    void load();
    return () => {
      active = false;
      window.clearTimeout(retryTimer);
    };
  }, [projectId, governed, role, policyRevision, usesRolePolicies, category]);
  if (
    !governed ||
    role === "owner" ||
    !permissions ||
    permissions.modes.every((value) => value === "publish")
  )
    return renderInDialog?.(null, busy) ?? null;
  const needsRead = permissions.modes.some((value) => value === "hidden");
  if (permissions.roleBased) {
    const notice = (
      <p className={className}>
        {permissions.consumer
          ? consumerNotice
          : "The project Owner manages access for your role."}
      </p>
    );
    return renderInDialog?.(notice, busy) ?? notice;
  }
  const defaultMode = needsRead ? "read" : "publish";
  const requestedMode = mode ?? defaultMode;
  const alreadyRequested = pending || sent;
  const sendRequest = async () => {
    setBusy(true);
    setError("");
    try {
      await governanceCall("request-access", {
        projectId: project.id,
        id: requestId,
        class: kind,
        mode: requestedMode,
      });
      setSubmittedId(requestId);
      setRequestId(createRequestId());
      setOpen(false);
      await onRefresh();
    } catch (e) {
      setError(String(e));
    } finally {
      setBusy(false);
    }
  };
  const permission = (
    <label>
      Permission
      <PermissionSelect
        label="Requested permission"
        value={requestedMode}
        disabled={busy}
        options={[
          { value: "read", label: "View only" },
          { value: "suggest", label: "Suggest changes" },
          { value: "publish", label: "Can edit" },
        ]}
        onChange={(value) => {
          setMode(value);
          setRequestId(createRequestId());
        }}
      />
    </label>
  );
  const send = (variant?: "primary") => (
    <Button
      size="sm"
      variant={variant}
      disabled={busy}
      onClick={() => void sendRequest()}
    >
      {busy ? "Sending…" : "Send request"}
    </Button>
  );
  if (renderInDialog)
    return renderInDialog(
      alreadyRequested ? (
        <p role="status">Access requested</p>
      ) : (
        <div className="index-access-request-fields">
          {permission}
          {error && <p role="alert">{error}</p>}
          <div className="actions">{send()}</div>
        </div>
      ),
      busy,
    );
  return (
    <>
      <Button
        className={className}
        size="sm"
        variant="secondary"
        disabled={busy || alreadyRequested}
        onClick={() => {
          setMode(defaultMode);
          setRequestId(createRequestId());
          setError("");
          setOpen(true);
        }}
      >
        {alreadyRequested
          ? "Access requested"
          : needsRead
            ? "Request access"
            : "Ask to edit"}
      </Button>
      {open && (
        <Modal
          title="Request access"
          closeLabel="Close access request"
          closeDisabled={busy}
          onClose={() => {
            if (!busy) setOpen(false);
          }}
          className="access-request-dialog"
          error={error}
          fullWidthError
          footer={
            <>
              <Button
                size="sm"
                variant="tertiary"
                disabled={busy}
                onClick={() => setOpen(false)}
              >
                Cancel
              </Button>
              {send("primary")}
            </>
          }
        >
          {permission}
        </Modal>
      )}
    </>
  );
}
