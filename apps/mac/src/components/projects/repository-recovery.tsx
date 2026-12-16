import { open } from "@tauri-apps/plugin-dialog";
import { useState } from "react";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { Modal } from "../ui/modal.js";
import { TextField } from "../ui/text-field.js";
import type { RepositorySource } from "./repository-picker.js";
import type { RepositoryController } from "./use-repositories.js";

type Verification = {
  state:
    "verified" | "different" | "needs-owner" | "unavailable" | "repairable";
  reason?: "github-sign-in" | "github-access" | "retry";
  message?: string;
  checkoutRemote?: string;
  previousRemote?: string;
  repository?: { id: string; fullName: string };
  matchingSource?: { id: string; name: string };
  alreadyConnected?: { id: string; name: string; path?: string };
  expectedRemoteKey?: string;
  expectedRevision?: number;
};

export type RecoverySelection = { path?: string; previousRemote: string };

export function RepositoryRecovery({
  source,
  projectId,
  projectName,
  owner,
  call,
  onClose,
  onConnected,
  onGitHub,
  onAddRepository,
  selection,
}: {
  source: RepositorySource;
  projectId: string;
  projectName: string;
  owner: boolean;
  call: RepositoryController["call"];
  onClose: (selection?: RecoverySelection) => void;
  onConnected: () => void;
  onGitHub: (selection: RecoverySelection) => void;
  onAddRepository?: () => void;
  selection?: RecoverySelection;
}) {
  const [path, setPath] = useState(selection?.path ?? source.path ?? undefined);
  const [previousRemote, setPreviousRemote] = useState(
    selection?.previousRemote ?? "",
  );
  const [verification, setVerification] = useState<Verification>();
  const [pending, setPending] = useState<"primary" | "check-again">();
  const [error, setError] = useState("");
  const [copied, setCopied] = useState(false);
  const [repairDetails, setRepairDetails] = useState(Boolean(previousRemote));
  const matching = verification?.matchingSource;
  const alreadyConnected = verification?.alreadyConnected;
  const folderPath = alreadyConnected?.path ?? path;
  const found =
    verification?.repository?.fullName ?? verification?.checkoutRemote;
  const state = verification?.state;
  const busy = pending !== undefined;
  const needsOwner = state === "needs-owner" && !owner;
  const repairable =
    owner &&
    verification?.state === "repairable" &&
    verification.repository &&
    verification.expectedRemoteKey !== undefined &&
    verification.expectedRevision !== undefined
      ? {
          expectedRemoteKey: verification.expectedRemoteKey,
          expectedRevision: verification.expectedRevision,
          expectedRepositoryId: verification.repository.id,
          fullName: verification.repository.fullName,
        }
      : null;

  async function run(
    task: () => Promise<void>,
    action: NonNullable<typeof pending> = "primary",
  ) {
    setError("");
    setCopied(false);
    setPending(action);
    try {
      await task();
    } catch (error) {
      setError(String(error));
    } finally {
      setPending(undefined);
    }
  }

  async function verify(folder: string) {
    if (!needsOwner || folder !== path) setVerification(undefined);
    const result = await call<Verification>("verify-source-folder", {
      projectId,
      sourceId: source.id,
      path: folder,
      ...(previousRemote.trim() && { previousRemote: previousRemote.trim() }),
    });
    setVerification(result);
    if (result.state === "needs-owner" && owner) setRepairDetails(true);
  }

  async function chooseFolder() {
    const selected = await open({
      directory: true,
      multiple: false,
      title: "Choose a repository folder",
      defaultPath: folderPath,
    });
    if (!selected) return;
    setPath(selected);
    await verify(selected);
  }

  async function connect() {
    if (!path) return;
    if (repairable) {
      await call("repair-source-folder", {
        projectId,
        sourceId: source.id,
        path,
        ...(previousRemote.trim() && { previousRemote: previousRemote.trim() }),
        expectedRemoteKey: repairable.expectedRemoteKey,
        expectedRevision: repairable.expectedRevision,
        expectedRepositoryId: repairable.expectedRepositoryId,
      });
    } else {
      await call("connect-source-folder", {
        projectId,
        sourceId: matching?.id ?? source.id,
        path,
        ...(remoteMismatch && { allowRemoteMismatch: true }),
      });
    }
    onConnected();
  }

  async function copyOwnerRequest() {
    const request = [
      `Could you verify the GitHub repository for the “${source.name}” source in the “${projectName}” Thencee project?`,
      ...(found ? [`My checkout points to ${found}.`] : []),
      "In Thencee, select the project and open Settings → General. Under Source folders, open this source’s options and choose Repair connection (or Locate Folder or Reconnect folder, if shown). Select a checkout. If the repository moved, enter its original GitHub repository to verify the move.",
      "Please let me know when I can check my folder again.",
    ].join("\n\n");
    try {
      await navigator.clipboard.writeText(request);
      setCopied(true);
    } catch {
      setError("Couldn’t copy the request. Try again.");
    }
  }

  const remoteMismatch =
    state === "different" &&
    !matching &&
    !verification?.message &&
    Boolean(verification?.checkoutRemote) &&
    (!source.path || path === source.path);
  const canConnect =
    state === "verified" || repairable || Boolean(matching) || remoteMismatch;
  const canCheck = Boolean(path) && (state !== "different" || repairDetails);
  const primary = alreadyConnected
    ? "Done"
    : repairable
      ? "Repair and connect"
      : matching
        ? "Connect matching source"
        : remoteMismatch
          ? "Connect anyway"
          : canConnect
            ? "Connect folder"
            : needsOwner
              ? "Copy request for owner"
              : !canCheck
                ? "Choose folder"
                : state === "unavailable"
                  ? "Retry"
                  : "Check folder";
  const originalRemote = verification?.previousRemote ?? previousRemote.trim();
  const movedRemote =
    repairable &&
    originalRemote &&
    originalRemote.toLowerCase() !== repairable.fullName.toLowerCase();
  const status = alreadyConnected
    ? `Already connected as ${alreadyConnected.name}.`
    : matching
      ? `Matches ${matching.name}.`
      : state === "verified"
        ? "Repository matches."
        : repairable
          ? previousRemote.trim()
            ? "Links the repository to this project and keeps shared history."
            : "Confirm the original repository to link it for the project and keep shared history."
          : state === "different"
            ? (verification?.message ??
              (remoteMismatch
                ? "This folder’s Git remote doesn’t match the team’s repository. You can still connect it, and the mismatch will be shown as a warning."
                : "This folder belongs to a different repository."))
            : needsOwner
              ? copied
                ? "Request copied. Send it to a project owner, then check again after they verify the repository."
                : "Ask a project owner to verify this repository. Check again after they finish."
              : state === "unavailable"
                ? "Couldn’t verify this folder."
                : "";
  const dismiss = () => {
    if (!busy) onClose(alreadyConnected ? undefined : { path, previousRemote });
  };

  return (
    <Modal
      title="Connect repository folder"
      className="repository-dialog"
      closeDisabled={busy}
      onClose={dismiss}
      error={error}
      fullWidthError
      footer={
        <>
          {!alreadyConnected && (
            <Button size="sm" disabled={busy} onClick={dismiss}>
              Later
            </Button>
          )}
          {needsOwner && path && (
            <Button
              size="sm"
              disabled={busy}
              onClick={() => void run(() => verify(path), "check-again")}
            >
              {pending === "check-again" && <ActivityIndicator />}
              Check again
            </Button>
          )}
          <Button
            size="sm"
            variant="primary"
            disabled={busy}
            onClick={
              alreadyConnected
                ? dismiss
                : () =>
                    void run(
                      canConnect
                        ? connect
                        : needsOwner
                          ? copyOwnerRequest
                          : canCheck
                            ? () => verify(path!)
                            : chooseFolder,
                    )
            }
          >
            {pending === "primary" && <ActivityIndicator />}
            {primary}
          </Button>
        </>
      }
    >
      <div className="repository-connection-summary">
        <dl className="repository-connection-details">
          <div>
            <dt>Source</dt>
            <dd>{source.repository?.fullName ?? source.name}</dd>
          </div>
          {folderPath && (
            <div>
              <dt>Folder</dt>
              <dd className="repository-connection-folder">
                <span>{folderPath}</span>
                {(canCheck || canConnect) && (
                  <Button
                    size="sm"
                    className="repository-source-options"
                    aria-label="Change folder"
                    disabled={busy}
                    onClick={() => void run(chooseFolder)}
                  >
                    Change
                  </Button>
                )}
              </dd>
            </div>
          )}
          {repairable ? (
            <div>
              <dt>Repository</dt>
              <dd>
                {movedRemote && (
                  <>
                    {originalRemote} <span aria-hidden="true">→</span>
                    <span className="sr-only"> to </span>{" "}
                  </>
                )}
                {repairable.fullName}
              </dd>
            </div>
          ) : (
            (state === "different" || state === "needs-owner") &&
            found &&
            !matching && (
              <div>
                <dt>Found</dt>
                <dd>{found}</dd>
              </div>
            )
          )}
        </dl>
      </div>
      <p role="status" className={status ? undefined : "sr-only"}>
        {status}
      </p>
      {verification?.state === "unavailable" &&
        verification.reason !== "retry" &&
        verification.reason && (
          <Button
            size="sm"
            disabled={busy}
            onClick={() => onGitHub({ path, previousRemote })}
          >
            {verification.reason === "github-sign-in"
              ? "Connect GitHub"
              : "Check GitHub access"}
          </Button>
        )}
      {state === "different" && !matching && owner && onAddRepository && (
        <Button size="sm" disabled={busy} onClick={onAddRepository}>
          Add as separate source
        </Button>
      )}
      {owner &&
        !source.repository &&
        !repairable &&
        !alreadyConnected &&
        (repairDetails ? (
          <TextField
            label="Original GitHub repository"
            hint="Previous owner/repository or GitHub URL."
            value={previousRemote}
            maxLength={300}
            disabled={busy}
            onChange={(event) => {
              setPreviousRemote(event.target.value);
              setVerification(undefined);
            }}
          />
        ) : (
          <Button
            size="sm"
            disabled={busy}
            onClick={() => setRepairDetails(true)}
          >
            My repository moved
          </Button>
        ))}
    </Modal>
  );
}
