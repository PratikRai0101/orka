import React, { useMemo, useState } from "react";
import { DownloadIcon, Share2Icon } from "lucide-react";
import type { SessionConflict } from "@portable/protocol";
import type {
  Project,
  SessionSnapshotDownload,
  ProjectResource as Resource,
} from "../../types.js";
import { IconButton } from "../ui/icon-button.js";
import { Icon } from "../ui/icon.js";
import { Button } from "../ui/button.js";
import { ConflictPanel } from "../reader/conflict-panel.js";
import { CopyLinkButton } from "../ui/copy-link-button.js";
import {
  ResourceMenuButton,
  resourceViewMenuActions,
  useBrowserHandoff,
} from "../library/resource-menu.js";
import { useDetailLayout } from "../reader/detail-layout.js";
import {
  detailFacts,
  detailMeta,
  sharingStatus,
} from "../reader/detail-facts.js";
import { SegmentedControl } from "../ui/segmented-control.js";
import { SessionLauncher } from "./session-launcher.js";
import { SessionView } from "./session-view.js";
import { TranscriptReader } from "./transcript-reader.js";
import { isConsumer } from "../access/knowledge-roles.js";
import { useMemberLabel } from "../access/member-names.js";
import { SkillActionTooltip } from "../skills/skill-action-tooltip.js";
import { useToasts } from "../ui/toasts.js";
import type { ResourceView } from "../reader/use-resource-view.js";
import type { ResourceActionHandlers } from "../library/use-resource-actions.js";

export interface SessionDetailProps {
  scope: string;
  resource: Resource;
  title: string;
  project: Project;
  user: string | null;
  deviceId: string;
  busy: boolean;
  accessRequest?: React.ReactNode;
  conflicts: SessionConflict[];
  view: ResourceView;
  actions: ResourceActionHandlers;
  offline: boolean;
  onError: (message: string) => void;
}

export function SessionDetail({
  scope,
  resource,
  title,
  project,
  user,
  deviceId,
  busy,
  accessRequest,
  conflicts,
  view,
  actions,
  offline,
  onError,
}: SessionDetailProps) {
  const layout = useDetailLayout();
  const { notify } = useToasts();
  const browserHandoff = useBrowserHandoff();
  const author = useMemberLabel(user)(resource.updatedBy);
  const resourceConflicts = conflicts.filter(
    (conflict) => conflict.resourceId === resource.resourceId,
  );
  const shared = !resource.local && resource.revision > 0;
  const menuActions = resourceViewMenuActions(view, true);
  const { sessionSelection, transcriptOnly } = view;
  const oversized = Boolean(resource.oversizedLocalSession);
  const status = oversized && !transcriptOnly ? null : sharingStatus(resource);
  const linkLabel = oversized
    ? "Copy shared snapshot link"
    : "Copy session link";
  const [conversationSnapshot, setConversationSnapshot] =
    useState<SessionSnapshotDownload | null>(null);
  const [transcriptSnapshot, setTranscriptSnapshot] =
    useState<SessionSnapshotDownload | null>(null);
  const [localRevision, setLocalRevision] = useState<string | null>(null);
  const localHandoff = useMemo(
    () =>
      transcriptOnly && localRevision
        ? { localContentRevision: localRevision }
        : null,
    [transcriptOnly, localRevision],
  );
  const displayedSnapshot = view.fullTranscript
    ? transcriptSnapshot
    : conversationSnapshot;
  const handoffSelection =
    localHandoff ??
    (!oversized &&
    sessionSelection !== null &&
    (displayedSnapshot?.conflictId ?? "") === view.preview
      ? displayedSnapshot
      : null);
  const version = view.sessionVersion ?? resource;
  const notes = [
    transcriptOnly && "The original transcript stays on this Mac.",
    transcriptOnly &&
      shared &&
      "Teammates can still open the last shared snapshot.",
    !oversized &&
      resource.local &&
      "This session is on this Mac and hasn’t been shared.",
    !oversized &&
      resource.localChanges &&
      "Local changes are only on this Mac. Shared links open the last shared snapshot.",
    resource.owner !== user &&
      (resource.source === "antigravity"
        ? !transcriptOnly &&
          "Starting in Antigravity uses the current snapshot as context for a new conversation."
        : "Resuming saves your continuation as a copy."),
  ].filter((note): note is string => Boolean(note));

  return (
    <SessionView
      key={view.sessionVersion ? "comparison" : "session"}
      id={resource.resourceId}
      contentKey={view.sessionContentKey}
      onConversationSnapshot={setConversationSnapshot}
      refreshOnMount={Boolean(
        resource.local || resource.localChanges || resource.fork,
      )}
      conflictId={view.preview}
      source={version.source}
      mode={view.fullTranscript ? "transcript" : "conversation"}
      transcriptOnly={transcriptOnly}
      raw={view.rawMarkdown}
      transcript={(readerRef) => (
        <TranscriptReader
          key={JSON.stringify([
            scope,
            deviceId,
            project.id,
            resource.resourceId,
            version.revision,
            version.source,
            transcriptOnly,
            version.files.map(({ path, hash }) => [path, hash]),
            view.preview,
          ])}
          readerRef={readerRef}
          id={resource.resourceId}
          conflictId={view.preview}
          localOriginal={transcriptOnly}
          busy={busy || sessionSelection === null}
          offline={offline && !transcriptOnly}
          onReady={view.onTranscriptReady}
          onSnapshotChange={setTranscriptSnapshot}
          onLocalRevisionChange={setLocalRevision}
          onDownload={
            transcriptOnly
              ? undefined
              : (snapshot) =>
                  void actions.exportZip(
                    snapshot ?? sessionSelection ?? undefined,
                    () =>
                      notify({
                        kind: "error",
                        title:
                          "Session changed. Reopen the transcript to download.",
                      }),
                  )
          }
        />
      )}
      offline={offline}
      shell={{
        layout,
        label: "Session",
        className: "resource-detail--session session-view",
        resource: resource.deleted ? undefined : resource,
        file: view.file,
        sessionSelection,
        handoffSelection,
        menuActions,
        title,
        status: (resource.fork || status) && (
          <div className="detail-status-row">
            {status}
            {resource.fork && (
              <span className="detail-status detail-status--neutral">
                Forked
                {resource.owner === user && (
                  <span className="sr-only">
                    . Opening continues this session; choose Fork and open to
                    create another.
                  </span>
                )}
              </span>
            )}
          </div>
        ),
        meta: detailMeta(resource, author),
        facts: detailFacts(resource, author),
        accessRequest,
        note: (notes.length > 0 || actions.launchError) && (
          <>
            {notes.map((note) => (
              <p className="detail-info-note" key={note}>
                {note}
              </p>
            ))}
            {actions.launchError && (
              <p
                className="detail-info-note detail-info-note--error"
                role="alert"
              >
                {actions.launchError}
              </p>
            )}
          </>
        ),
        infoActions: !resource.deleted && (
          <div className="detail-info-actions">
            {!resource.deleted && (
              <ResourceMenuButton
                resource={resource}
                file={view.file}
                sessionSelection={sessionSelection}
                handoffSelection={handoffSelection}
                extraActions={menuActions}
              />
            )}
            {shared && !resource.deleted && (
              <SkillActionTooltip label={linkLabel}>
                <CopyLinkButton
                  usageEvent="resource_link_copied"
                  iconOnly
                  nativeTooltip={false}
                  value={`orka://project/${project.id}/${resource.resourceId}`}
                  label={linkLabel}
                  disabled={busy}
                  onError={onError}
                />
              </SkillActionTooltip>
            )}
            {!view.fullTranscript && sessionSelection !== null && (
              <SkillActionTooltip label="Download session">
                <IconButton
                  icon={DownloadIcon}
                  size="sm"
                  variant="tertiary"
                  aria-label="Download session"
                  disabled={busy}
                  onClick={() => void actions.exportZip(sessionSelection)}
                />
              </SkillActionTooltip>
            )}
          </div>
        ),
        primaryActions:
          localHandoff && browserHandoff.available && !resource.deleted ? (
            <Button
              size="sm"
              variant="secondary"
              disabled={busy || offline}
              onClick={(event) => {
                const trigger = event.currentTarget;
                browserHandoff.open(resource, localHandoff, () => trigger);
              }}
            >
              <Icon icon={Share2Icon} size="sm" />
              Share handoff link…
            </Button>
          ) : (
            !oversized &&
            !resource.deleted && (
              <SessionLauncher
                resource={resource}
                project={project}
                scope={scope}
                busy={busy}
                actions={actions}
                sessionSelection={sessionSelection}
                onShareHandoff={
                  browserHandoff.available && handoffSelection !== null
                    ? (returnFocus) =>
                        browserHandoff.open(
                          resource,
                          handoffSelection,
                          returnFocus,
                        )
                    : undefined
                }
                onError={onError}
              />
            )
          ),
        context: resourceConflicts.map((conflict) => (
          <ConflictPanel
            key={conflict.id}
            conflict={conflict}
            deviceId={deviceId}
            user={user}
            owner={resource.owner}
            sharingOff={resource.deleted && project.sharing?.session === false}
            recovery={resource.deleted && !conflict.candidate.deleted}
            multipleCandidates={resourceConflicts.length > 1}
            canCopy={
              !resource.deleted ||
              (conflict.candidate.owner === user &&
                (!resource.access ||
                  (resource.access.mode !== "hidden" &&
                    (!resource.access.create ||
                      resource.access.create === "publish"))))
            }
            canPublish={!resource.access || resource.access.mode === "publish"}
            consumer={isConsumer(project)}
            projectRole={project.role}
            busy={busy}
            localTranscript={
              oversized && !resource.deleted
                ? {
                    selected: transcriptOnly,
                    onSelect: () => view.setPreview(""),
                  }
                : undefined
            }
            preview={view.preview}
            onPreview={(conflictId) => {
              if (oversized && !conflictId) view.viewSharedSession();
              else view.setPreview(conflictId);
            }}
            onResolve={(action, conflictId, selected) =>
              void actions.sessionAction(
                action,
                conflictId,
                selected,
                resource.deleted && !conflict.candidate.deleted,
              )
            }
          />
        )),
        toolbar: !transcriptOnly && (
          <SegmentedControl
            label="Session view"
            value={view.fullTranscript ? "transcript" : "conversation"}
            options={[
              { value: "conversation", label: "Conversation" },
              { value: "transcript", label: "Transcript" },
            ]}
            onChange={(mode) => view.setFullTranscript(mode === "transcript")}
          />
        ),
      }}
    />
  );
}
