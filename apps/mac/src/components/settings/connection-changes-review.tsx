import {
  memo,
  useCallback,
  useContext,
  useEffect,
  useId,
  useMemo,
  useRef,
  useState,
} from "react";
import { createRequestId } from "../../lib/request-id.js";
import { ActivityIndicator } from "../ui/activity-indicator.js";
import { Button } from "../ui/button.js";
import { LoadingRegion } from "../ui/loading-region.js";
import { Modal } from "../ui/modal.js";
import {
  applyBatch,
  applyFailure,
  changeDetail,
  changeKey,
  changeTitle,
  CHECK_LIMIT,
  countLabel,
  formatCount,
  continueReview,
  kindNames,
  outcomeSummary,
  revertBatches,
  revertEffects,
  revertProblem,
  revertRetryable,
  skipGroups,
  startReview,
  type RevertBatch,
  type RevertCall,
  type RevertItem,
  type RevertTarget,
  type Review,
  type ReviewChange,
  type ReviewWalk,
} from "./connection-changes-model.js";
import { RevertInFlight } from "./settings-shared.js";

export interface ReviewSource {
  label: string;
  targets: RevertTarget[];
}

const sampleChange = (n: number): ReviewChange => ({
  key: `sample-${n}`,
  projectId: "sample",
  connectionId: "sample",
  resourceId: `sample-${n}`,
  status: "eligible",
  kind: "memory",
  title: "Release checklist notes",
  expectedRevision: 2,
  targetRevision: 1,
  operation: "restore_revision",
});
const sampleReview: Review = {
  changes: [sampleChange(1), sampleChange(2), sampleChange(3)],
  more: false,
  unchecked: false,
  continued: false,
  refused: [],
  walk: startReview([]),
};

const listFormat = new Intl.ListFormat("en", {
  style: "long",
  type: "conjunction",
});

function ChangeText({ title, meta }: { title: string; meta: string }) {
  return (
    <span className="connection-change-text">
      <strong title={title}>{title}</strong>
      <span title={meta}>{meta}</span>
    </span>
  );
}

const SKIPS_LISTED = 3;
const MADE_MEANWHILE =
  "Changes made while you review show when you open the review again.";

interface SkipGroupRows {
  detail: string;
  rows: { key: string; title: string; meta: string }[];
}

const SkipGroup = memo(function SkipGroup({ detail, rows }: SkipGroupRows) {
  const [open, setOpen] = useState(false);
  const id = useId();
  return (
    <>
      <div className="connection-skip-head">
        <p id={`${id}label`}>
          {detail} · {formatCount(rows.length)}
        </p>
        {rows.length > SKIPS_LISTED && (
          <Button
            size="sm"
            variant="tertiary"
            aria-expanded={open}
            aria-controls={id}
            aria-describedby={`${id}label`}
            onClick={() => setOpen((value) => !value)}
          >
            {open ? "Show fewer" : `Show all ${formatCount(rows.length)}`}
          </Button>
        )}
      </div>
      <ul
        id={id}
        className="connection-changes-list connection-skip-list"
        aria-labelledby={`${id}label`}
      >
        {(open ? rows : rows.slice(0, SKIPS_LISTED)).map((row) => (
          <li key={row.key} className="connection-change">
            <ChangeText title={row.title} meta={row.meta} />
          </li>
        ))}
      </ul>
    </>
  );
});

function SkippedChanges({
  label,
  groups,
}: {
  label: string;
  groups: SkipGroupRows[];
}) {
  const id = useId();
  return (
    <div role="group" aria-labelledby={id} className="connection-changes-group">
      <p id={id} className="connection-changes-label">
        {label}
      </p>
      {groups.map((group) => (
        <SkipGroup key={group.detail} {...group} />
      ))}
    </div>
  );
}

export function ConnectionChangesReview({
  call,
  source,
  projectName,
  connectionLabel,
  onClose,
}: {
  call: RevertCall;
  source: ReviewSource;
  projectName: (projectId: string) => string;
  connectionLabel?: (connectionId: string) => string;
  onClose: () => void;
}) {
  const [review, setReview] = useState<Review | null>(null);
  const [loadError, setLoadError] = useState("");
  const [loadRetryable, setLoadRetryable] = useState(true);
  const [checking, setChecking] = useState(false);
  const [selected, setSelected] = useState<ReadonlySet<string>>(new Set());
  const [step, setStep] = useState<"preview" | "confirm" | "results">(
    "preview",
  );
  const [batches, setBatches] = useState<RevertBatch[] | null>(null);
  const [outcomes, setOutcomes] = useState<ReadonlyMap<string, RevertItem[]>>(
    new Map(),
  );
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState("");
  const active = useRef(true);
  const inFlight = useRef(false);
  const heading = useRef<HTMLHeadingElement>(null);
  const primary = useRef<HTMLButtonElement>(null);
  const focusAfterStep = useRef<"heading" | "primary" | null>(null);
  const loading = useRef<AbortController | null>(null);
  const lastLoad = useRef<{
    walk: ReviewWalk;
    previous: Review | null;
  } | null>(null);
  const { targets } = source;

  useEffect(() => {
    active.current = true;
    return () => {
      active.current = false;
    };
  }, []);

  const markReverting = useContext(RevertInFlight);
  useEffect(() => () => markReverting(false), [markReverting]);

  useEffect(() => () => loading.current?.abort(), []);
  const load = useCallback(
    async (walk: ReviewWalk, previous: Review | null) => {
      loading.current?.abort();
      const controller = new AbortController();
      loading.current = controller;
      lastLoad.current = { walk, previous };
      if (previous) setChecking(true);
      else setReview(null);
      setLoadError("");
      try {
        const loaded = await continueReview(
          call,
          walk,
          previous,
          controller.signal,
        );
        if (controller.signal.aborted) return;
        const known = new Set(previous?.changes.map((change) => change.key));
        setReview(loaded);
        setSelected((current) => {
          const next = new Set(previous ? current : []);
          for (const change of loaded.changes)
            if (change.status === "eligible" && !known.has(change.key))
              next.add(change.key);
          return next;
        });
      } catch (error) {
        if (controller.signal.aborted) return;
        setLoadError(revertProblem(error));
        setLoadRetryable(revertRetryable(error));
      } finally {
        if (!controller.signal.aborted) setChecking(false);
      }
    },
    [call],
  );
  useEffect(() => {
    void load(startReview(targets), null);
  }, [load, targets]);
  const loadAgain = () => {
    const attempt = lastLoad.current;
    if (attempt) void load(attempt.walk, attempt.previous);
  };

  useEffect(() => {
    if (focusAfterStep.current === "heading") heading.current?.focus();
    if (focusAfterStep.current === "primary") primary.current?.focus();
    focusAfterStep.current = null;
  }, [step]);

  const changes = review?.changes ?? [];
  const chosen = changes.filter(
    (change) => change.status === "eligible" && selected.has(change.key),
  );
  const meta = useMemo(() => {
    const projects = new Set(targets.map((target) => target.projectId));
    const connections = new Set(targets.map((target) => target.connectionId));
    return (change: RevertTarget & RevertItem, detail?: string) =>
      [
        change.kind && kindNames[change.kind],
        detail,
        projects.size > 1 && projectName(change.projectId),
        connections.size > 1 && connectionLabel?.(change.connectionId),
      ]
        .filter(Boolean)
        .join(" · ");
  }, [targets, projectName, connectionLabel]);
  const skips = useMemo(
    () =>
      skipGroups(review?.changes ?? []).map(({ detail, skipped }) => ({
        detail,
        rows: skipped.map((change) => ({
          key: change.key,
          title: changeTitle(change),
          meta: meta(change),
        })),
      })),
    [review, meta],
  );

  const goTo = (next: typeof step, focus: "heading" | "primary") => {
    focusAfterStep.current = focus;
    setStep(next);
  };
  const reviewMore = (walk: ReviewWalk) => {
    setBatches(null);
    setOutcomes(new Map());
    setApplyError("");
    goTo("preview", "heading");
    void load(walk, null);
  };

  async function apply() {
    if (inFlight.current) return;
    inFlight.current = true;
    markReverting(true);
    const plan = batches ?? revertBatches(chosen, createRequestId);
    const done = new Map(outcomes);
    setBatches(plan);
    setApplying(true);
    setApplyError("");
    heading.current?.focus();
    let succeeded = false;
    try {
      for (const batch of plan) {
        if (done.has(batch.requestId)) continue;
        done.set(batch.requestId, await applyBatch(call, batch));
        if (!active.current) return;
        setOutcomes(new Map(done));
      }
      succeeded = true;
      goTo("results", "heading");
    } catch (error) {
      if (!active.current) return;
      const finished = plan
        .filter((batch) => done.has(batch.requestId))
        .reduce((sum, batch) => sum + batch.items.length, 0);
      setApplyError(
        applyFailure(
          error,
          finished,
          plan.reduce((sum, batch) => sum + batch.items.length, 0),
        ),
      );
      if (!revertRetryable(error)) goTo("results", "heading");
    } finally {
      inFlight.current = false;
      markReverting(false, succeeded);
      if (active.current) setApplying(false);
    }
  }

  const previewed = new Map(changes.map((change) => [change.key, change]));
  const results = (batches ?? []).flatMap(
    ({ requestId, projectId, connectionId }) =>
      (outcomes.get(requestId) ?? []).map((item) => {
        const key = changeKey({ projectId, connectionId }, item.resourceId);
        return {
          key,
          item: { ...previewed.get(key), ...item, projectId, connectionId },
        };
      }),
  );
  const outcomeList = results.length > 0 && (
    <ul className="connection-changes-list" aria-label="Revert outcomes">
      {results.map(({ key, item }) => (
        <li key={key} className="connection-change">
          <ChangeText
            title={changeTitle(item)}
            meta={meta(item, changeDetail(item))}
          />
        </li>
      ))}
    </ul>
  );
  const revertSent = batches !== null;
  const titles = {
    preview: "Preview changes",
    confirm: "Confirm revert",
    results: "Revert results",
  };
  const finishedKeys = new Set(results.map(({ key }) => key));
  const remaining = chosen.filter((change) => !finishedKeys.has(change.key));
  const selectedProjects = listFormat.format(
    [
      ...new Set(remaining.map((change) => projectName(change.projectId))),
    ].sort(),
  );

  return (
    <Modal
      title="Revert connection changes"
      size="wide"
      className="connection-changes-dialog"
      closeDisabled={applying}
      error={applyError}
      fullWidthError
      onClose={() => {
        if (!inFlight.current) onClose();
      }}
      onEscapeKeyDown={(event) => {
        if (inFlight.current) event.preventDefault();
      }}
      footer={
        step === "results" ? (
          <>
            {review && !applyError && (review.more || review.unchecked) && (
              <Button size="sm" onClick={() => reviewMore(review.walk)}>
                Review more changes
              </Button>
            )}
            <Button size="sm" variant="primary" ref={primary} onClick={onClose}>
              Done
            </Button>
          </>
        ) : (
          <>
            <Button
              size="sm"
              disabled={applying || revertSent}
              onClick={() =>
                step === "preview" ? onClose() : goTo("preview", "primary")
              }
            >
              {step === "preview" ? "Cancel" : "Back"}
            </Button>
            <Button
              size="sm"
              variant="primary"
              ref={primary}
              disabled={
                applying || checking || Boolean(loadError) || !chosen.length
              }
              onClick={() =>
                step === "preview" ? goTo("confirm", "heading") : void apply()
              }
            >
              {applying && <ActivityIndicator />}
              {applying
                ? "Reverting changes…"
                : step === "confirm"
                  ? applyError
                    ? "Try again"
                    : `Revert ${countLabel(chosen.length, "change", "changes")}`
                  : chosen.length
                    ? `Revert ${countLabel(chosen.length, "change", "changes")}…`
                    : "Revert changes…"}
            </Button>
          </>
        )
      }
    >
      <div className="connection-changes-heading">
        <h3 ref={heading} tabIndex={-1}>
          {titles[step]}
        </h3>
        <p title={source.label}>{source.label}</p>
      </div>
      {step === "preview" && (
        <LoadingRegion
          id="connection-changes-review"
          label="Checking changes…"
          className="connection-changes-review"
          data={review}
          sample={sampleReview}
          loading={!review && !loadError}
          empty={
            review?.changes.length === 0 &&
            !review.unchecked &&
            review.refused.length === 0
          }
          emptyMessage={<p>No changes are available to revert.</p>}
          error={
            loadError ? (
              <p role="alert">
                Couldn’t check the changes: {loadError}.{" "}
                {loadRetryable && (
                  <Button
                    size="sm"
                    onClick={() => {
                      heading.current?.focus();
                      loadAgain();
                    }}
                  >
                    Try again
                  </Button>
                )}
              </p>
            ) : undefined
          }
        >
          {(loaded) => {
            const shown = loaded.changes;
            const ready = shown.filter(
              (change) => change.status === "eligible",
            );
            const all = ready.every((change) => selected.has(change.key));
            return (
              <>
                <p role="status">
                  {countLabel(ready.length, "change", "changes")} can be
                  reverted · {formatCount(shown.length - ready.length)} skipped
                </p>
                {loaded.continued && <p>{MADE_MEANWHILE}</p>}
                {loaded.refused.map(({ projectId, problem }) => (
                  <p key={projectId}>
                    Couldn’t check {projectName(projectId)}: {problem}.
                  </p>
                ))}
                {loaded.more && (
                  <p>
                    There are more changes than one review shows. Revert these,
                    then review the rest.
                  </p>
                )}
                {loaded.unchecked && (
                  <div className="connection-changes-further">
                    <p>
                      Each check reads up to {formatCount(CHECK_LIMIT)} recorded
                      changes per connection, and there are more to check.
                    </p>
                    <Button
                      size="sm"
                      disabled={checking}
                      onClick={() => {
                        heading.current?.focus();
                        void load(loaded.walk, loaded);
                      }}
                    >
                      {checking && <ActivityIndicator />}
                      {checking ? "Checking…" : "Check further"}
                    </Button>
                  </div>
                )}
                {ready.length > 0 && (
                  <div className="connection-changes-group">
                    <label className="settings-check connection-changes-all">
                      <input
                        type="checkbox"
                        checked={all}
                        ref={(input) => {
                          if (input)
                            input.indeterminate = !all && selected.size > 0;
                        }}
                        onChange={() =>
                          setSelected(
                            new Set(
                              all ? [] : ready.map((change) => change.key),
                            ),
                          )
                        }
                      />
                      Select all eligible changes
                    </label>
                    <ul
                      className="connection-changes-list"
                      aria-label="Changes to revert"
                    >
                      {ready.map((change) => (
                        <li key={change.key}>
                          <label className="connection-change">
                            <input
                              type="checkbox"
                              checked={selected.has(change.key)}
                              onChange={() =>
                                setSelected((current) => {
                                  const next = new Set(current);
                                  if (!next.delete(change.key))
                                    next.add(change.key);
                                  return next;
                                })
                              }
                            />
                            <ChangeText
                              title={changeTitle(change)}
                              meta={meta(change, changeDetail(change))}
                            />
                          </label>
                        </li>
                      ))}
                    </ul>
                  </div>
                )}
                {skips.length > 0 && (
                  <SkippedChanges label="Skipped changes" groups={skips} />
                )}
              </>
            );
          }}
        </LoadingRegion>
      )}
      {step === "confirm" && (
        <>
          <p>
            Revert {results.length > 0 && "the remaining "}
            {countLabel(
              remaining.length,
              "selected change",
              "selected changes",
            )}{" "}
            in {selectedProjects}? The service skips items edited or made
            unavailable after this preview.
          </p>
          <ul className="connection-changes-effects">
            {revertEffects(remaining).map((line) => (
              <li key={line}>{line}</li>
            ))}
          </ul>
          {outcomeList && (
            <div className="connection-changes-group">
              <p role="status" className="connection-changes-label">
                So far: {outcomeSummary(results.map(({ item }) => item))}
              </p>
              {outcomeList}
            </div>
          )}
        </>
      )}
      {step === "results" && (
        <>
          <p role="status">
            {results.length
              ? outcomeSummary(results.map(({ item }) => item))
              : "No changes were reverted."}
          </p>
          <p>{MADE_MEANWHILE}</p>
          {outcomeList}
          {skips.length > 0 && (
            <SkippedChanges label="Skipped in the preview" groups={skips} />
          )}
        </>
      )}
    </Modal>
  );
}
