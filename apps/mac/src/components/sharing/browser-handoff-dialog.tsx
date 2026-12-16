import { createRequestId } from "../../lib/request-id.js";
import {
  CheckIcon,
  CopyIcon,
  GlobeIcon,
  MessagesSquareIcon,
  ShieldAlertIcon,
} from "lucide-react";
import React, { useEffect, useId, useRef, useState } from "react";
import type {
  HandoffSessionSelection,
  LocalHandoffSelection,
  Project,
  ProjectResource,
  SessionSnapshotDownload,
} from "../../types.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { Modal } from "../ui/modal.js";
import { invoke } from "../platform/product-command.js";
import { readsToolCalls } from "../projects/source-label.js";
import {
  consumerHandoffNotice,
  isConsumer,
} from "../access/knowledge-roles.js";
import { fileSize } from "./share-dialog.js";
import { Switch } from "../ui/switch.js";
import { TextField } from "../ui/text-field.js";
import "./browser-handoff-dialog.css";

const NOTE_LIMIT = 500;
const MEMORY_LIMIT = 50;
const SKILL_LIMIT = 50;
const SNAPSHOT_CHANGED =
  "The session or a selected memory changed. Reopen the handoff to review it again.";
const SKILL_SNAPSHOT_CHANGED =
  "The session or a selected memory or skill changed. Reopen the handoff to review it again.";
const PUBLIC_ACCESS =
  "Anyone with the link can view and download this redacted copy.";
const SECRET_PREFIX = "HANDOFF_SECRET:";

export interface HandoffCandidateMemory {
  version: string;
  id: string;
  slug: string;
  title: string;
  scope: "local" | "shared";
  preselected: boolean;
  byteSize: number;
  redactionCount: number;
}

export interface HandoffCandidateSkill {
  id: string;
  version: string;
  title: string;
  scope: "local" | "shared";
  sourceLabel?: string;
}

export interface HandoffCandidates {
  sessionSnapshot: (SessionSnapshotDownload | LocalHandoffSelection) & {
    title: string;
  };
  session: {
    id: string;
    title: string;
    source: string;
    messageCount: number;
    toolCallCount: number;
  };
  memories: HandoffCandidateMemory[];
  skills?: HandoffCandidateSkill[];
}

export interface CreateHandoffReceipt {
  id: string;
  url: string;
  createdAt: string;
  expiresAt: string;
  requestId: string;
  redactionCount: number;
  messageCount: number;
  toolCallCount: number;
  memoryCount: number;
  skillCount?: number;
}

export function handoffSourceLabel(source?: string | null) {
  switch (source) {
    case "claude":
      return "Claude Code";
    case "codex":
      return "Codex";
    case "pi":
      return "Pi";
    case "opencode":
      return "OpenCode";
    case "antigravity":
      return "Antigravity";
    default:
      return source?.trim() || "Session";
  }
}

export function formatHandoffDate(iso?: string | null) {
  if (!iso) return null;
  const parsed = Date.parse(iso);
  if (!Number.isFinite(parsed)) return null;
  return new Intl.DateTimeFormat(undefined, {
    month: "short",
    day: "numeric",
    year: "numeric",
  }).format(new Date(parsed));
}

function countLabel(count: number, singular: string, plural: string) {
  return `${count} ${count === 1 ? singular : plural}`;
}

function HandoffAttachmentHeader({
  title,
  count,
  selectedCount,
  limit,
  disabled,
  onSelectAll,
  onClear,
}: {
  title: string;
  count: number;
  selectedCount: number;
  limit: number;
  disabled: boolean;
  onSelectAll: () => void;
  onClear: () => void;
}) {
  return (
    <div className="browser-handoff-attachment-header">
      <span className="browser-handoff-section-label">{title}</span>
      {count > 0 && (
        <div className="browser-handoff-attachment-controls">
          <Button
            size="sm"
            variant="tertiary"
            className="browser-handoff-bulk-action"
            disabled={disabled || selectedCount >= Math.min(count, limit)}
            onClick={onSelectAll}
          >
            {count > limit ? `Select up to ${limit}` : "Select all"}
          </Button>
          <Button
            size="sm"
            variant="tertiary"
            className="browser-handoff-bulk-action"
            disabled={disabled || selectedCount === 0}
            onClick={onClear}
          >
            Clear
          </Button>
        </div>
      )}
    </div>
  );
}

function HandoffSkillOptions({
  supported,
  skills,
  selected,
  disabled,
  onSelectAll,
  onClear,
  onToggleSkill,
}: {
  supported: boolean;
  skills: HandoffCandidateSkill[];
  selected: ReadonlySet<string>;
  disabled: boolean;
  onSelectAll: () => void;
  onClear: () => void;
  onToggleSkill: (id: string) => void;
}) {
  const available = skills.length > 0;
  const selectionFull = selected.size >= SKILL_LIMIT;
  return (
    <section className="browser-handoff-skills" aria-label="Project skills">
      <HandoffAttachmentHeader
        title="Project skills"
        count={skills.length}
        selectedCount={selected.size}
        limit={SKILL_LIMIT}
        disabled={disabled}
        onSelectAll={onSelectAll}
        onClear={onClear}
      />
      {available ? (
        <>
          <div
            className="browser-handoff-skill-list"
            role="group"
            aria-label="Project skills to attach"
          >
            {skills.map((skill) => {
              const checked = selected.has(skill.id);
              const rowDisabled = disabled || (!checked && selectionFull);
              const scope = skill.scope === "shared" ? "Shared" : "Local";
              return (
                <label
                  key={skill.id}
                  className="browser-handoff-skill-row"
                  data-disabled={rowDisabled || undefined}
                >
                  <input
                    type="checkbox"
                    checked={checked}
                    disabled={rowDisabled}
                    aria-label={
                      skill.sourceLabel
                        ? `${skill.title}, ${skill.sourceLabel}, ${scope}`
                        : undefined
                    }
                    onChange={() => onToggleSkill(skill.id)}
                  />
                  <span className="browser-handoff-skill-label">
                    <span
                      className="browser-handoff-skill-title"
                      title={skill.title}
                    >
                      {skill.title}
                    </span>
                    {skill.sourceLabel && (
                      <span
                        className="browser-handoff-skill-source"
                        title={skill.sourceLabel}
                      >
                        {skill.sourceLabel}
                      </span>
                    )}
                  </span>
                  <span className="browser-handoff-badge">{scope}</span>
                </label>
              );
            })}
          </div>
          <p className="browser-handoff-status">
            {selected.size} of {skills.length} selected
            {selected.size > 0 && " · Redacted text in ZIP"}
          </p>
          {skills.length > SKILL_LIMIT && (
            <p className="browser-handoff-status">
              {selectionFull
                ? "50 skills selected. Uncheck one to choose another."
                : "Choose up to 50 skills per handoff."}
            </p>
          )}
        </>
      ) : (
        <p className="browser-handoff-empty">
          {supported
            ? "No project skills available to attach."
            : "Skill attachments are unavailable on this service."}
        </p>
      )}
    </section>
  );
}

function selectAttachments(
  current: string[],
  candidates: { id: string }[],
  limit: number,
) {
  const remaining = candidates.filter(({ id }) => !current.includes(id));
  return [
    ...current,
    ...remaining.slice(0, limit - current.length).map(({ id }) => id),
  ];
}

function validateReceiptUrl(
  raw: unknown,
  linkOrigin: string | null,
  projectHandoffId: string | null,
): string {
  const invalid = "The Thencee service returned an unexpected handoff link.";
  if (typeof raw !== "string" || !raw || !linkOrigin) throw new Error(invalid);
  let url: URL;
  let expected: URL;
  try {
    url = new URL(raw);
    expected = new URL(linkOrigin);
  } catch {
    throw new Error(invalid);
  }
  if (url.protocol !== "https:" && url.protocol !== "http:")
    throw new Error(invalid);
  const validPath =
    projectHandoffId === null
      ? /^\/handoff\/[a-f0-9]{64}$/.test(url.pathname)
      : /^[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}$/.test(
          projectHandoffId,
        ) && url.pathname === `/handoff/${projectHandoffId}`;
  if (
    url.origin !== expected.origin ||
    !validPath ||
    url.username ||
    url.password ||
    url.search ||
    url.hash
  )
    throw new Error(invalid);
  return url.href;
}

const DEFAULT_SECRET_MESSAGE =
  "Thencee found a secret it couldn’t remove from this handoff, so nothing was sent.";

function parseHandoffFailure(failure: unknown): {
  kind: "secret" | "general";
  message: string;
  preserveRequestId: boolean;
} {
  const objectFailure =
    failure && typeof failure === "object"
      ? (failure as {
          message?: unknown;
          kind?: unknown;
          preserveRequestId?: unknown;
        })
      : null;
  const raw = (
    typeof objectFailure?.message === "string"
      ? objectFailure.message
      : failure instanceof Error
        ? failure.message
        : String(failure)
  ).trim();
  const isSecret =
    objectFailure?.kind === "secret" || raw.startsWith(SECRET_PREFIX);
  const cleanMessage = raw.startsWith(SECRET_PREFIX)
    ? raw.slice(SECRET_PREFIX.length).trim()
    : raw;
  if (isSecret) {
    return {
      kind: "secret",
      message: cleanMessage || DEFAULT_SECRET_MESSAGE,
      preserveRequestId: false,
    };
  }
  if (typeof objectFailure?.preserveRequestId === "boolean") {
    return {
      kind: "general",
      message: cleanMessage || "Couldn’t create handoff link.",
      preserveRequestId: objectFailure.preserveRequestId,
    };
  }
  const terminal =
    /^(400|404|409|413|422):/.test(raw) ||
    /^Invalid\b/.test(raw) ||
    raw.includes("This request ID was already used") ||
    raw.includes("Use a new request ID") ||
    raw.includes("doesn’t support browser handoffs") ||
    raw.includes("doesn't support browser handoffs") ||
    raw.includes("Handoff unavailable") ||
    /too large for your (?:Thencee|Orka) service/.test(raw) ||
    raw.includes("too large to send") ||
    raw.includes("exceeds payload size limit") ||
    raw.includes("no longer available") ||
    raw.includes("Account or service changed") ||
    raw.includes("Session not found") ||
    raw.includes("no readable conversation") ||
    raw.includes("Choose a session to hand off") ||
    raw.includes("Keep the handoff note to ") ||
    raw.includes("Browser handoffs support Claude Code") ||
    raw.includes("rejected this handoff") ||
    raw.includes("Nothing was shared");
  return {
    kind: "general",
    message: cleanMessage || "Couldn’t create handoff link.",
    preserveRequestId: !terminal,
  };
}

export function BrowserHandoffDialog({
  resource,
  sessionSelection,
  accountId,
  serviceOrigin,
  linkOrigin,
  supportsSkills = false,
  project,
  stale,
  onConversationStale,
  onOpenHandoffs,
  onClose,
  onCloseAutoFocus,
}: {
  resource: ProjectResource;
  sessionSelection?: HandoffSessionSelection;
  accountId: string | null;
  serviceOrigin?: string;
  linkOrigin: string | null;
  supportsSkills?: boolean;
  project?: Pick<Project, "id" | "name" | "knowledgeRole">;
  stale: boolean;
  onConversationStale?: (resourceId: string) => void;
  onOpenHandoffs?: () => void;
  onClose: () => void;
  onCloseAutoFocus?: (event: Event) => void;
}) {
  const [initialScope] = useState(() => ({ accountId, serviceOrigin }));
  const scopeChanged =
    !accountId ||
    !serviceOrigin ||
    accountId !== initialScope.accountId ||
    serviceOrigin !== initialScope.serviceOrigin;

  const [candidates, setCandidates] = useState<HandoffCandidates | null>(null);
  const [loading, setLoading] = useState(!(stale || scopeChanged));
  const [snapshotChanged, setSnapshotChanged] = useState("");
  const [loadError, setLoadError] = useState("");
  const [loadAttempt, setLoadAttempt] = useState(0);

  const [selectedIds, setSelectedIds] = useState<string[]>([]);
  const [selectedSkillIds, setSelectedSkillIds] = useState<string[]>([]);
  const [handoffNote, setHandoffNote] = useState("");
  const [includeToolCalls, setIncludeToolCalls] = useState(false);
  const [shareProjectId, setShareProjectId] = useState<string | null>(null);
  const [refusedProject, setRefusedProject] = useState(false);

  const [submitting, setSubmitting] = useState(false);
  const [submitError, setSubmitError] = useState<{
    kind: "secret" | "general";
    message: string;
  } | null>(null);
  const [receipt, setReceipt] = useState<
    (CreateHandoffReceipt & { projectName: string | null }) | null
  >(null);
  const [copyStatus, setCopyStatus] = useState("");
  const [receiptError, setReceiptError] = useState("");

  const showReceipt = Boolean(receipt && !scopeChanged);
  const showStale =
    !showReceipt &&
    (scopeChanged || Boolean(snapshotChanged) || (stale && !submitting));

  const activeRef = useRef(true);
  const scopeRef = useRef({ accountId, serviceOrigin });
  scopeRef.current = { accountId, serviceOrigin };
  const pendingRequestRef = useRef<{
    signature: string;
    requestId: string;
  } | null>(null);
  const copyButtonRef = useRef<HTMLButtonElement>(null);
  const secretAlertRef = useRef<HTMLDivElement>(null);
  const openingHandoffsRef = useRef(false);
  const toolsSwitchId = useId();
  const toolsHintId = useId();
  const projectSwitchId = useId();
  const projectHintId = useId();

  useEffect(() => {
    activeRef.current = true;
    return () => {
      activeRef.current = false;
    };
  }, []);

  useEffect(() => {
    if (receipt && !scopeChanged) copyButtonRef.current?.focus();
  }, [receipt, scopeChanged]);

  useEffect(() => {
    if (
      submitError?.kind === "secret" &&
      typeof secretAlertRef.current?.scrollIntoView === "function"
    ) {
      secretAlertRef.current.scrollIntoView({ block: "nearest" });
    }
  }, [submitError]);

  useEffect(() => {
    if (showStale || !accountId || !serviceOrigin) {
      setLoading(false);
      return;
    }
    let canceled = false;
    setLoading(true);
    setLoadError("");
    setSubmitError(null);
    pendingRequestRef.current = null;
    void invoke<HandoffCandidates>("handoff_candidates", {
      sessionId: resource.resourceId,
      sessionSnapshot: sessionSelection,
      accountId,
      serviceOrigin,
      ...(supportsSkills && { includeSkills: true }),
    })
      .then((result) => {
        if (canceled || !activeRef.current) return;
        setCandidates(result);
        setSelectedIds(
          result.memories
            .filter((memory) => memory.preselected)
            .slice(0, MEMORY_LIMIT)
            .map((memory) => memory.id),
        );
        setIncludeToolCalls(false);
        setSelectedSkillIds(
          result.skills?.slice(0, SKILL_LIMIT).map((skill) => skill.id) ?? [],
        );
        pendingRequestRef.current = null;
      })
      .catch((failure: unknown) => {
        if (canceled || !activeRef.current) return;
        setCandidates(null);
        const { message } = parseHandoffFailure(failure);
        if (
          message === SNAPSHOT_CHANGED ||
          message === SKILL_SNAPSHOT_CHANGED
        ) {
          if (message === SNAPSHOT_CHANGED && !sessionSelection?.conflictId)
            onConversationStale?.(resource.resourceId);
          setSnapshotChanged(message);
        } else setLoadError(message);
      })
      .finally(() => {
        if (!canceled && activeRef.current) setLoading(false);
      });
    return () => {
      canceled = true;
    };
  }, [
    loadAttempt,
    resource.resourceId,
    sessionSelection,
    accountId,
    serviceOrigin,
    showStale,
    supportsSkills,
    onConversationStale,
  ]);

  const memories = candidates?.memories ?? [];
  const selectedSet = new Set(selectedIds);
  const selectedMemories = memories.filter((memory) =>
    selectedSet.has(memory.id),
  );
  const orderedMemoryIds = selectedMemories.map((memory) => memory.id);
  const skills = supportsSkills ? (candidates?.skills ?? []) : [];
  const selectedSkillSet = new Set(selectedSkillIds);
  const selectedSkills = skills.filter((skill) =>
    selectedSkillSet.has(skill.id),
  );
  const selectionFull = selectedIds.length >= MEMORY_LIMIT;
  const trimmedNote = handoffNote.trim();
  const noteChars = Array.from(trimmedNote).length;
  const noteTooLong = noteChars > NOTE_LIMIT;
  const hasMessages = (candidates?.session.messageCount ?? 0) > 0;
  const hasTools = (candidates?.session.toolCallCount ?? 0) > 0;
  const effectiveIncludeTools = hasTools && includeToolCalls;
  const selectedProject = shareProjectId === project?.id ? project : undefined;
  const projectUnavailable = shareProjectId !== null && !selectedProject;
  const consumer = isConsumer(project) || refusedProject;
  const selectionSignature = JSON.stringify([
    resource.resourceId,
    orderedMemoryIds,
    trimmedNote,
    effectiveIncludeTools,
    selectedSkills.map(({ id, version }) => [id, version]),
    shareProjectId,
  ]);

  const toggleMemory = (id: string) => {
    setSubmitError(null);
    setSelectedIds((current) => {
      if (current.includes(id)) return current.filter((item) => item !== id);
      return current.length < MEMORY_LIMIT ? [...current, id] : current;
    });
  };

  const selectAllMemories = () => {
    setSubmitError(null);
    setSelectedIds((current) =>
      selectAttachments(current, memories, MEMORY_LIMIT),
    );
  };

  const clearMemories = () => {
    setSubmitError(null);
    setSelectedIds([]);
  };

  const toggleSkill = (id: string) => {
    setSubmitError(null);
    setSelectedSkillIds((current) => {
      if (current.includes(id)) return current.filter((item) => item !== id);
      return current.length < SKILL_LIMIT ? [...current, id] : current;
    });
  };

  const selectAllSkills = () => {
    setSubmitError(null);
    setSelectedSkillIds((current) =>
      selectAttachments(current, skills, SKILL_LIMIT),
    );
  };

  const clearSkills = () => {
    setSubmitError(null);
    setSelectedSkillIds([]);
  };

  const submit = async () => {
    if (
      submitting ||
      loading ||
      showStale ||
      !candidates ||
      !hasMessages ||
      noteTooLong ||
      projectUnavailable ||
      !accountId ||
      !serviceOrigin
    )
      return;
    const requestId =
      pendingRequestRef.current?.signature === selectionSignature
        ? pendingRequestRef.current.requestId
        : createRequestId();
    pendingRequestRef.current = { signature: selectionSignature, requestId };
    const startedAccount = accountId;
    const startedService = serviceOrigin;
    setSubmitting(true);
    setSubmitError(null);
    try {
      const result = await invoke<CreateHandoffReceipt>("create_handoff", {
        input: {
          sessionId: resource.resourceId,
          sessionSnapshot: candidates.sessionSnapshot,
          memoryIds: orderedMemoryIds,
          memoryVersions: Object.fromEntries(
            selectedMemories.map((memory) => [memory.id, memory.version]),
          ),
          handoffNote: trimmedNote || null,
          includeToolCalls: effectiveIncludeTools,
          ...(selectedProject && { projectId: selectedProject.id }),
          ...(selectedSkills.length > 0 && {
            skillVersions: Object.fromEntries(
              selectedSkills.map((skill) => [skill.id, skill.version]),
            ),
          }),
          requestId,
          accountId: startedAccount,
          serviceOrigin: startedService,
        },
      });
      if (
        !activeRef.current ||
        scopeRef.current.accountId !== startedAccount ||
        scopeRef.current.serviceOrigin !== startedService
      )
        return;
      let validatedUrl: string;
      try {
        validatedUrl = validateReceiptUrl(
          result?.url,
          linkOrigin,
          selectedProject ? (result?.id ?? "") : null,
        );
      } catch (error) {
        throw {
          kind: "general",
          message:
            error instanceof Error
              ? error.message
              : "The Thencee service returned an unexpected handoff link.",
          preserveRequestId: true,
        };
      }
      pendingRequestRef.current = null;
      setReceipt({
        ...result,
        url: validatedUrl,
        projectName: selectedProject?.name ?? null,
      });
      setCopyStatus("");
      setReceiptError("");
    } catch (failure: unknown) {
      if (
        !activeRef.current ||
        scopeRef.current.accountId !== startedAccount ||
        scopeRef.current.serviceOrigin !== startedService
      )
        return;
      const parsed = parseHandoffFailure(failure);
      if (
        parsed.message === SNAPSHOT_CHANGED ||
        parsed.message === SKILL_SNAPSHOT_CHANGED
      ) {
        pendingRequestRef.current = null;
        if (
          parsed.message === SNAPSHOT_CHANGED &&
          !candidates.sessionSnapshot.conflictId
        )
          onConversationStale?.(resource.resourceId);
        setSnapshotChanged(parsed.message);
        return;
      }
      if (!parsed.preserveRequestId) {
        pendingRequestRef.current = null;
      }
      if (parsed.message === consumerHandoffNotice) {
        setRefusedProject(true);
        setShareProjectId(null);
        return;
      }
      setSubmitError({ kind: parsed.kind, message: parsed.message });
    } finally {
      if (activeRef.current) setSubmitting(false);
    }
  };

  const copyLink = async () => {
    if (!receipt || scopeChanged) return;
    try {
      await navigator.clipboard.writeText(receipt.url);
      setCopyStatus("Link copied.");
      setReceiptError("");
    } catch {
      setCopyStatus("");
      setReceiptError(
        "Couldn’t copy the link. Select it and copy it manually.",
      );
    }
  };

  const sessionTitle = candidates?.session.title || resource.title;
  const source = candidates?.session.source ?? resource.source;
  const sessionSource = handoffSourceLabel(source);
  const localHandoff = Boolean(sessionSelection?.localContentRevision);
  const toolCallsRead = !localHandoff && readsToolCalls(resource.source);
  const expiresLabel = formatHandoffDate(receipt?.expiresAt);

  const footer = showReceipt ? (
    <>
      {onOpenHandoffs && (
        <Button
          size="sm"
          variant="tertiary"
          onClick={() => {
            openingHandoffsRef.current = true;
            onClose();
            onOpenHandoffs();
          }}
        >
          Manage links
        </Button>
      )}
      <Button size="sm" onClick={onClose}>
        Done
      </Button>
    </>
  ) : showStale ? (
    <Button
      size="sm"
      variant="tertiary"
      disabled={submitting}
      onClick={onClose}
    >
      Close
    </Button>
  ) : loadError && !candidates ? (
    <>
      <Button size="sm" variant="tertiary" onClick={onClose}>
        Cancel
      </Button>
      <Button
        size="sm"
        variant="primary"
        onClick={() => setLoadAttempt((value) => value + 1)}
      >
        Try again
      </Button>
    </>
  ) : (
    <>
      <Button
        size="sm"
        variant="tertiary"
        disabled={submitting}
        onClick={onClose}
      >
        Cancel
      </Button>
      <Button
        size="sm"
        variant="primary"
        disabled={
          submitting ||
          loading ||
          !candidates ||
          !hasMessages ||
          noteTooLong ||
          projectUnavailable
        }
        onClick={() => void submit()}
      >
        {submitting && <ActivityIndicator />}
        {submitting
          ? "Creating link…"
          : submitError
            ? "Try again"
            : "Create handoff link"}
      </Button>
    </>
  );

  return (
    <Modal
      title={showReceipt ? "Handoff link ready" : "Share handoff link"}
      size="wide"
      className="browser-handoff-dialog"
      closeDisabled={submitting}
      error={
        !showReceipt && !showStale && submitError?.kind === "general"
          ? submitError.message
          : undefined
      }
      fullWidthError
      footer={footer}
      onClose={() => {
        if (!submitting) onClose();
      }}
      onEscapeKeyDown={(event) => {
        if (submitting) event.preventDefault();
      }}
      onCloseAutoFocus={(event) => {
        if (openingHandoffsRef.current) {
          openingHandoffsRef.current = false;
          event.preventDefault();
          return;
        }
        onCloseAutoFocus?.(event);
      }}
    >
      <section className="browser-handoff-session" aria-label="Session summary">
        <span className="browser-handoff-session-icon" aria-hidden="true">
          <Icon icon={MessagesSquareIcon} size="md" variant="secondary" />
        </span>
        <div className="browser-handoff-session-meta">
          <p className="browser-handoff-session-title" title={sessionTitle}>
            {sessionTitle}
          </p>
          <div className="browser-handoff-session-facts">
            <span className="browser-handoff-badge">{sessionSource}</span>
            {candidates && (
              <span>
                {countLabel(
                  candidates.session.messageCount,
                  "message",
                  "messages",
                )}
                {toolCallsRead &&
                  ` · ${countLabel(
                    candidates.session.toolCallCount,
                    "tool call",
                    "tool calls",
                  )}`}
              </span>
            )}
          </div>
        </div>
      </section>

      {showReceipt && receipt ? (
        <div className="browser-handoff-receipt">
          <div className="browser-handoff-address">
            <TextField
              label="Handoff link"
              value={receipt.url}
              readOnly
              spellCheck={false}
              onFocus={(event) => event.currentTarget.select()}
            />
            <Button
              ref={copyButtonRef}
              variant="primary"
              onClick={() => void copyLink()}
            >
              <Icon icon={copyStatus ? CheckIcon : CopyIcon} size="sm" />
              Copy link
            </Button>
          </div>
          <div className="browser-handoff-disclosure">
            <Icon icon={GlobeIcon} size="sm" variant="secondary" />
            <p>
              {receipt.projectName
                ? `Only current members of ${receipt.projectName} can open this link.`
                : PUBLIC_ACCESS}
            </p>
          </div>
          <div>
            <Button
              size="sm"
              onClick={() => {
                setReceiptError("");
                void invoke("open_web_link", { url: receipt.url }).catch(() =>
                  setReceiptError(
                    "Couldn’t open your browser. Copy the link to open it manually.",
                  ),
                );
              }}
            >
              Preview in browser
            </Button>
          </div>
          <dl className="browser-handoff-summary" aria-label="Handoff contents">
            <div>
              <dt>Conversation</dt>
              <dd>
                {countLabel(receipt.messageCount, "message", "messages")}
                {receipt.toolCallCount > 0
                  ? ` · ${countLabel(receipt.toolCallCount, "tool call", "tool calls")}`
                  : ""}
              </dd>
            </div>
            <div>
              <dt>Memories</dt>
              <dd>{countLabel(receipt.memoryCount, "memory", "memories")}</dd>
            </div>
            {supportsSkills && receipt.skillCount !== undefined && (
              <div>
                <dt>Skills</dt>
                <dd>{countLabel(receipt.skillCount, "skill", "skills")}</dd>
              </div>
            )}
            <div>
              <dt>Redactions</dt>
              <dd>
                {countLabel(receipt.redactionCount, "redaction", "redactions")}
              </dd>
            </div>
            <div>
              <dt>Expires</dt>
              <dd>{expiresLabel ?? "In 7 days"}</dd>
            </div>
          </dl>
          {receiptError && (
            <p className="browser-handoff-alert" role="alert">
              {receiptError}
            </p>
          )}
          <p className="browser-handoff-status" role="status">
            {copyStatus ||
              (!receipt.projectName &&
                "Copy this link before closing. Thencee cannot show it again.")}
          </p>
        </div>
      ) : showStale ? (
        <p className="browser-handoff-alert" role="alert">
          {scopeChanged
            ? "Account or service changed. Open the handoff again."
            : snapshotChanged
              ? sessionSelection && snapshotChanged === SNAPSHOT_CHANGED
                ? "The content changed. Reopen the session to review it before sharing."
                : snapshotChanged
              : "This session is no longer available. Close this dialog to continue."}
        </p>
      ) : loading ? (
        <div className="browser-handoff-loading" aria-busy="true">
          <p className="browser-handoff-status" role="status">
            Loading handoff options…
          </p>
          <div className="browser-handoff-skeleton" aria-hidden="true">
            <span />
            <span />
            <span />
          </div>
        </div>
      ) : loadError ? (
        <p className="browser-handoff-alert" role="alert">
          {loadError}
        </p>
      ) : candidates ? (
        <div className="browser-handoff-form">
          <div className="browser-handoff-form-scroll">
            {!hasMessages && (
              <p className="browser-handoff-alert" role="alert">
                This session has no readable conversation to hand off.
              </p>
            )}
            {(project || shareProjectId !== null) && (
              <div className="browser-handoff-tools">
                <div className="browser-handoff-tools-copy">
                  <label htmlFor={projectSwitchId}>
                    Restrict to project members
                  </label>
                  <p
                    id={projectHintId}
                    role={
                      projectUnavailable || refusedProject ? "alert" : undefined
                    }
                  >
                    {projectUnavailable
                      ? "This project is now unavailable. Turn off the restriction to choose an unlisted link."
                      : consumer
                        ? consumerHandoffNotice
                        : `Recipients must sign in to ${project?.name}.`}
                  </p>
                </div>
                <Switch
                  id={projectSwitchId}
                  checked={shareProjectId !== null}
                  disabled={submitting || (consumer && shareProjectId === null)}
                  aria-describedby={projectHintId}
                  onChange={(event) => {
                    setSubmitError(null);
                    setShareProjectId(
                      event.currentTarget.checked
                        ? (project?.id ?? null)
                        : null,
                    );
                  }}
                />
              </div>
            )}
            <div className="browser-handoff-attachments">
              <section
                className="browser-handoff-memories"
                aria-label="Project memories"
              >
                <HandoffAttachmentHeader
                  title="Project memories"
                  count={memories.length}
                  selectedCount={orderedMemoryIds.length}
                  limit={MEMORY_LIMIT}
                  disabled={submitting}
                  onSelectAll={selectAllMemories}
                  onClear={clearMemories}
                />
                {memories.length === 0 ? (
                  <p className="browser-handoff-empty">
                    No project memories available to attach.
                  </p>
                ) : (
                  <div
                    className="browser-handoff-memory-list"
                    role="group"
                    aria-label="Project memories to attach"
                  >
                    {memories.map((memory) => {
                      const checked = selectedSet.has(memory.id);
                      const disabled =
                        submitting || (!checked && selectionFull);
                      return (
                        <label
                          key={memory.id}
                          className="browser-handoff-memory-row"
                          data-disabled={disabled || undefined}
                        >
                          <input
                            type="checkbox"
                            checked={checked}
                            disabled={disabled}
                            onChange={() => toggleMemory(memory.id)}
                          />
                          <span
                            className="browser-handoff-memory-title"
                            title={memory.title}
                          >
                            {memory.title}
                          </span>
                          <span className="browser-handoff-memory-meta">
                            <span className="browser-handoff-badge">
                              {memory.scope === "shared" ? "Shared" : "Local"}
                            </span>
                            <span className="browser-handoff-size">
                              {fileSize(memory.byteSize)}
                            </span>
                            {memory.redactionCount > 0 && (
                              <span
                                className="browser-handoff-redactions"
                                title={`${countLabel(memory.redactionCount, "secret", "secrets")} will be redacted`}
                              >
                                {memory.redactionCount} redacted
                              </span>
                            )}
                          </span>
                        </label>
                      );
                    })}
                  </div>
                )}
                {memories.length > 0 && (
                  <p className="browser-handoff-status">
                    {orderedMemoryIds.length} of {memories.length} selected
                  </p>
                )}
                {memories.length > MEMORY_LIMIT && (
                  <p className="browser-handoff-status">
                    {selectionFull
                      ? "50 memories selected. Uncheck one to choose another."
                      : "Choose up to 50 memories per handoff."}
                  </p>
                )}
              </section>
              <HandoffSkillOptions
                supported={supportsSkills}
                skills={skills}
                selected={selectedSkillSet}
                disabled={submitting}
                onSelectAll={selectAllSkills}
                onClear={clearSkills}
                onToggleSkill={toggleSkill}
              />
            </div>

            <TextField
              label="Handoff note (optional)"
              placeholder="What should the next person focus on?"
              value={handoffNote}
              disabled={submitting}
              hint={
                handoffNote.length > 0 && !noteTooLong
                  ? `${noteChars} / ${NOTE_LIMIT} characters`
                  : undefined
              }
              error={
                noteTooLong
                  ? `Keep the handoff note to ${NOTE_LIMIT} characters or fewer.`
                  : undefined
              }
              onChange={(event) => {
                setSubmitError(null);
                setHandoffNote(event.currentTarget.value);
              }}
            />

            <div className="browser-handoff-tools">
              <div className="browser-handoff-tools-copy">
                <label htmlFor={toolsSwitchId}>Include tool calls</label>
                <p id={toolsHintId}>
                  {hasTools
                    ? "Tool inputs and outputs are redacted and size-capped."
                    : localHandoff
                      ? "This handoff includes conversation text only."
                      : toolCallsRead
                        ? "This session has no tool calls."
                        : `Handoffs don’t include tool calls from ${sessionSource} sessions.`}
                </p>
              </div>
              <Switch
                id={toolsSwitchId}
                checked={effectiveIncludeTools}
                disabled={submitting || !hasTools}
                aria-describedby={toolsHintId}
                onChange={(event) => {
                  setSubmitError(null);
                  setIncludeToolCalls(event.currentTarget.checked);
                }}
              />
            </div>

            {submitError?.kind === "secret" && (
              <div
                ref={secretAlertRef}
                className="browser-handoff-alert browser-handoff-alert--secret"
                role="alert"
              >
                <Icon icon={ShieldAlertIcon} size="sm" />
                <div>
                  <strong>Secret blocked this handoff</strong>
                  <p>{submitError.message}</p>
                  <p>
                    {selectedSkills.length > 0
                      ? toolCallsRead
                        ? "Uncheck a memory or skill, or turn off tool calls, then try again."
                        : "Uncheck a memory or skill, then try again."
                      : toolCallsRead
                        ? "Uncheck a memory or turn off tool calls, then try again."
                        : "Uncheck a memory, then try again."}
                  </p>
                </div>
              </div>
            )}
          </div>

          <div className="browser-handoff-disclosure">
            <Icon icon={GlobeIcon} size="sm" variant="secondary" />
            <p>
              {shareProjectId === null
                ? PUBLIC_ACCESS
                : "This handoff requires project membership."}{" "}
              Expires in 7 days.
            </p>
          </div>
        </div>
      ) : null}
    </Modal>
  );
}
