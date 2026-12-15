import { useProductView } from "../platform/desktop-usage.js";
import {
  useCallback,
  useEffect,
  useRef,
  useState,
  type Dispatch,
  type SetStateAction,
} from "react";
import { useQuery } from "@tanstack/react-query";
import { invoke } from "../platform/product-command.js";
import type { SessionConflict } from "@portable/protocol";
import type { ProjectResource as Resource } from "../../types.js";
import type { Inspection, SessionSnapshotSelection } from "../../types.js";

export type ResourceComparison = "changes" | { conflictId: string };

export interface ResourceView {
  file: string;
  setFile: Dispatch<SetStateAction<string>>;
  inspection: Inspection | null;
  inspectionError: string;
  retryInspection: () => void;
  preview: string;
  setPreview: (conflictId: string) => void;
  viewSharedSession: () => void;
  sessionVersion?: Resource;
  sessionContentKey: string;
  sessionSelection?: SessionSnapshotSelection | null;
  fullTranscript: boolean;
  transcriptOnly: boolean;
  setFullTranscript: Dispatch<SetStateAction<boolean>>;
  changes: boolean;
  setChanges: Dispatch<SetStateAction<boolean>>;
  rawMarkdown: boolean;
  setRawMarkdown: Dispatch<SetStateAction<boolean>>;
  canRenderMarkdown: boolean;
  onTranscriptReady: () => void;
}

const readerFile = (resource?: Resource) =>
  resource?.kind === "skill"
    ? "SKILL.md"
    : resource?.kind === "session"
      ? "session.jsonl"
      : (resource?.files[0]?.path ?? "");

export const resourceInspection = (
  scope: string,
  deviceId: string | undefined,
  resource: Resource | undefined,
  file = readerFile(resource),
  version?: { shared?: boolean; preview?: string; conflict?: SessionConflict },
) => ({
  queryKey: [
    "resource-inspection",
    scope,
    deviceId,
    resource?.projectId,
    resource?.resourceId,
    resource?.revision,
    Boolean(version?.shared),
    file,
    resource?.files.find((item) => item.path === file)?.hash,
    version?.preview ?? "",
    version?.conflict?.revision,
    version?.conflict?.candidate.files,
  ],
  queryFn: async ({ signal }: { signal: AbortSignal }) => {
    const result = await invoke<Inspection>("inspect_resource", {
      id: resource?.resourceId,
      file,
      conflictId: version?.preview || null,
      maxBytes: null,
    });
    if (signal.aborted) throw new Error("Resource inspection canceled");
    return result;
  },
});

export function useResourceView(
  resourceId: string,
  resource: Resource | undefined,
  conflicts: SessionConflict[],
  scope: string,
  deviceId?: string,
  sharedSession?: Resource,
): ResourceView {
  const loaded = Boolean(resource);
  const defaultFile = readerFile(resource);
  const selectionKey = JSON.stringify([
    scope,
    deviceId,
    resourceId,
    loaded,
    defaultFile,
  ]);
  const [file, setFile] = useState(defaultFile);
  const [selection, setSelection] = useState(selectionKey);
  const [chosenPreview, setPreview] = useState<string | null>("");
  const preview =
    chosenPreview ||
    (resource?.kind === "session" && resource.deleted
      ? (conflicts.find(
          (c) => c.resourceId === resource.resourceId && !c.candidate.deleted,
        )?.id ?? "")
      : "");
  const [showTranscript, setFullTranscript] = useState(false);
  const selectedSharedSession =
    chosenPreview === null ? sharedSession : undefined;
  const transcriptOnly = Boolean(
    resource?.oversizedLocalSession && !preview && !selectedSharedSession,
  );
  const fullTranscript = transcriptOnly || showTranscript;
  const [changes, setChanges] = useState(false);
  const [rawMarkdown, setRawMarkdown] = useState(false);
  const id = resource?.resourceId;
  const kind = resource?.kind;
  useEffect(() => {
    setRawMarkdown(false);
  }, [resourceId, file, preview]);
  useEffect(() => {
    setFile(defaultFile);
    setSelection(selectionKey);
    setChanges(false);
    setFullTranscript(false);
    setPreview("");
  }, [selectionKey, defaultFile]);
  useEffect(() => {
    if (
      (preview && !conflicts.some((c) => c.id === preview)) ||
      (chosenPreview === null && !sharedSession)
    )
      setPreview("");
  }, [chosenPreview, conflicts, preview, sharedSession]);
  const sessionConflicts = conflicts.filter(
    (item) =>
      item.resourceId === id &&
      item.candidate.projectId === resource?.projectId,
  );
  const conflict = sessionConflicts.find((item) => item.id === preview);
  const sessionVersion =
    kind === "session" && sessionConflicts.length
      ? (conflict?.candidate ?? selectedSharedSession ?? resource)
      : undefined;
  const sessionSelection = transcriptOnly
    ? null
    : !sessionVersion
      ? undefined
      : sessionVersion.deleted
        ? null
        : {
            conflictId: conflict?.id,
            reviewed: {
              projectId: sessionVersion.projectId,
              resourceId: sessionVersion.resourceId,
              source: sessionVersion.source,
              files: sessionVersion.files.map(({ path, hash }) => ({
                path,
                hash,
              })),
            },
          };
  const sessionContentKey =
    (sessionVersion ?? resource)?.files.map((item) => item.hash).join(":") ??
    "";
  const enabled = Boolean(
    selection === selectionKey &&
    id &&
    file &&
    (!preview || conflict) &&
    kind !== "session",
  );
  const inspection = useQuery({
    ...resourceInspection(scope, deviceId, resource, file, {
      shared: Boolean(sessionVersion),
      preview,
      conflict,
    }),
    enabled,
  });
  const transcriptKey = JSON.stringify([
    selectionKey,
    resource?.revision,
    preview,
    transcriptOnly,
  ]);
  const [readyTranscript, setReadyTranscript] = useState<string | null>(null);
  const onTranscriptReady = useCallback(
    () => setReadyTranscript(transcriptKey),
    [transcriptKey],
  );
  const reading = useRef<{ id?: string; revision?: number }>({});
  const [updatedRevision, setUpdatedRevision] = useState<string>();
  useEffect(() => {
    const revision = resource?.revision;
    if (
      id &&
      revision &&
      reading.current.id === id &&
      reading.current.revision !== undefined &&
      reading.current.revision !== revision
    ) {
      setUpdatedRevision(JSON.stringify([scope, id, revision]));
    } else if (reading.current.id !== id) setUpdatedRevision(undefined);
    reading.current = { id, revision };
  }, [id, resource?.revision, scope]);
  useProductView(
    ((enabled && inspection.data) ||
      (kind === "session" &&
        fullTranscript &&
        readyTranscript === transcriptKey)) &&
      updatedRevision === JSON.stringify([scope, id, resource?.revision])
      ? "resource_revision_viewed"
      : undefined,
    updatedRevision,
  );
  useProductView(
    kind === "session" && loaded
      ? `session_reader_viewed:${fullTranscript ? "transcript" : "conversation"}`
      : undefined,
    resourceId,
  );
  useProductView(
    kind === "skill" && enabled && inspection.data
      ? "skill_file_viewed"
      : undefined,
    JSON.stringify([resourceId, file]),
  );
  useProductView(
    changes && enabled && inspection.data?.previous != null
      ? "resource_revisions_compared"
      : undefined,
    resourceId,
  );
  return {
    file,
    setFile,
    inspection: enabled ? (inspection.data ?? null) : null,
    inspectionError:
      enabled && inspection.error ? String(inspection.error) : "",
    retryInspection: () => {
      if (enabled) void inspection.refetch();
    },
    preview,
    setPreview,
    viewSharedSession: () => {
      setPreview(null);
      if (transcriptOnly) setFullTranscript(true);
    },
    sessionVersion,
    sessionSelection,
    sessionContentKey: sessionVersion
      ? `shared:${sessionContentKey}`
      : sessionContentKey,
    fullTranscript,
    transcriptOnly,
    setFullTranscript,
    changes,
    setChanges,
    rawMarkdown,
    setRawMarkdown,
    onTranscriptReady,
    canRenderMarkdown:
      resource?.kind !== "session" && /\.(md|markdown|mdown)$/i.test(file),
  };
}
