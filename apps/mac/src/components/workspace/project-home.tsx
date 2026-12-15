import {
  ChevronRightIcon,
  FileIcon,
  LayersIcon,
  MessagesSquareIcon,
  ScrollTextIcon,
} from "lucide-react";
import React, { useLayoutEffect, useMemo, useRef, useState } from "react";
import type { Project, ProjectResource as Resource } from "../../types.js";
import { ResourceItemMenu } from "../library/resource-menu.js";
import {
  resourceDisplayTitle,
  sessionFallbackTitle,
} from "../library/resource-presentation.js";
import {
  useSessionTitles,
  type SessionTitleCache,
} from "../sessions/use-session-titles.js";
import {
  skillSummaryKey,
  useSkillSummaries,
} from "../skills/use-skill-summaries.js";
import { useMemberLabel } from "../access/member-names.js";
import { Button } from "../ui/button.js";
import { EmptyState } from "../ui/empty-state.js";
import type { LocalKind } from "../library/use-local-resources.js";
import "./project-home.css";

const collections = [
  { kind: "memory", label: "Memories", noun: "Memory", icon: LayersIcon },
  { kind: "skill", label: "Skills", noun: "Skill", icon: FileIcon },
  { kind: "plan", label: "Plans", noun: "Plan", icon: ScrollTextIcon },
  {
    kind: "session",
    label: "Sessions",
    noun: "Session",
    icon: MessagesSquareIcon,
  },
] as const;

type TitleRetry =
  { status: "pending" } | { status: "succeeded"; resources: Resource[] };

function updatedTime(value: string, now: number) {
  const date = new Date(value);
  if (!Number.isFinite(date.getTime())) return null;
  const minutes = Math.max(0, Math.floor((now - date.getTime()) / 60_000));
  if (minutes < 1) return "just now";
  if (minutes < 60)
    return `${minutes} ${minutes === 1 ? "minute" : "minutes"} ago`;
  const hours = Math.floor(minutes / 60);
  if (hours < 24) return `${hours} ${hours === 1 ? "hour" : "hours"} ago`;
  const days = Math.floor(hours / 24);
  if (days < 7) return `${days} ${days === 1 ? "day" : "days"} ago`;
  return date.toLocaleDateString(undefined, {
    month: "short",
    day: "numeric",
    year:
      date.getFullYear() === new Date(now).getFullYear()
        ? undefined
        : "numeric",
  });
}

export function ProjectHome({
  scope,
  titleCache,
  project,
  resources,
  pendingCounts,
  user,
  onNavigate,
  onOpen,
  checklist,
  overlay,
}: {
  checklist?: React.ReactNode;
  overlay?: React.ReactNode;
  scope: string;
  titleCache: SessionTitleCache;
  project: Project;
  resources: Resource[];
  pendingCounts: readonly LocalKind[];
  user?: string | null;
  onNavigate: (kind: Resource["kind"]) => void;
  onOpen: (resource: Resource) => void;
}) {
  const memberName = useMemberLabel(user ?? null);
  const items = useMemo(
    () =>
      resources.filter(
        (item) => item.projectId === project.id && !item.deleted,
      ),
    [resources, project.id],
  );
  const recent = useMemo(
    () =>
      [...items]
        .sort(
          (a, b) =>
            (Date.parse(b.updatedAt) || 0) - (Date.parse(a.updatedAt) || 0),
        )
        .slice(0, 6),
    [items],
  );
  const sessionTitles = useSessionTitles(recent, true, titleCache);
  const [titleRetry, setTitleRetry] = useState<TitleRetry>();
  const updatesHeading = useRef<HTMLHeadingElement>(null);
  const retryButton = useRef<HTMLButtonElement>(null);
  const retrying = titleRetry?.status === "pending";
  const { loading, unavailable } = sessionTitles;

  useLayoutEffect(() => {
    if (!retrying || loading) return;
    if (unavailable) {
      setTitleRetry(undefined);
      return;
    }
    if (retryButton.current?.matches(":focus")) updatesHeading.current?.focus();
    setTitleRetry({ status: "succeeded", resources: recent });
  }, [retrying, loading, unavailable, recent]);
  const skillSummaries = useSkillSummaries(recent, scope);
  const pendingTitles = new Set(
    recent
      .filter((item) =>
        item.kind === "skill"
          ? skillSummaries[skillSummaryKey(item)] === undefined
          : item.kind === "session" &&
            !item.oversizedLocalSession &&
            loading &&
            !retrying &&
            sessionTitles.previews[item.resourceId] === undefined,
      )
      .map((item) => item.resourceId),
  );
  const titleNotice = retrying
    ? "Retrying session titles…"
    : unavailable && !loading
      ? "Some session titles are unavailable."
      : null;
  const titleRetrySucceeded =
    titleRetry?.status === "succeeded" && titleRetry.resources === recent;
  const announcement =
    titleNotice ??
    (titleRetrySucceeded
      ? "Finished checking session titles."
      : pendingTitles.size > 0
        ? "Loading recent updates…"
        : "");
  const now = Date.now();

  return (
    <div className="project-home">
      <div className="project-home-overview">
        <section className="home-overview-totals" aria-label="Project totals">
          {collections.map(({ kind, label, icon: CollectionIcon }) => {
            const count = pendingCounts.some((pending) => pending === kind)
              ? null
              : items.filter((item) => item.kind === kind).length;
            return (
              <button
                type="button"
                className="home-overview-total"
                key={kind}
                onClick={() => onNavigate(kind)}
              >
                <span className="home-overview-total-icon" aria-hidden="true">
                  <CollectionIcon
                    size={16}
                    strokeWidth={1.75}
                    focusable="false"
                  />
                </span>
                <span className="home-overview-total-text">
                  <span className="sr-only">View </span>
                  <span className="home-overview-total-label">{label}</span>
                  <strong aria-hidden={count === null ? true : undefined}>
                    {count ?? "—"}
                  </strong>
                </span>
              </button>
            );
          })}
        </section>
        <div
          className="home-overview-columns"
          data-checklist={checklist ? "" : undefined}
        >
          {checklist}
          <section
            className="home-updates"
            aria-labelledby="home-updates-title"
          >
            <h2 id="home-updates-title" ref={updatesHeading} tabIndex={-1}>
              Recent updates
            </h2>
            <span className="sr-only" role="status" aria-atomic="true">
              {announcement}
            </span>
            {titleNotice && (
              <div className="home-updates-status">
                <span aria-hidden="true">{titleNotice}</span>
                <Button
                  ref={retryButton}
                  size="sm"
                  variant="tertiary"
                  aria-disabled={retrying || undefined}
                  onClick={() => {
                    if (retrying) return;
                    setTitleRetry({ status: "pending" });
                    sessionTitles.retry();
                  }}
                >
                  Retry
                </Button>
              </div>
            )}
            {recent.length ? (
              <ul
                className="home-updates-list"
                aria-label="Recently updated resources"
              >
                {recent.map((item, index) => {
                  const collection = collections.find(
                    ({ kind }) => kind === item.kind,
                  )!;
                  const title =
                    item.kind === "session"
                      ? sessionFallbackTitle(
                          sessionTitles.previews[item.resourceId]?.title ||
                            item.title,
                        )
                      : (item.kind === "skill" &&
                          skillSummaries[skillSummaryKey(item)]?.name) ||
                        resourceDisplayTitle(item.title, project.path);
                  const actor = memberName(item.updatedBy);
                  const time = updatedTime(item.updatedAt, now);
                  return (
                    <li key={item.resourceId}>
                      <ResourceItemMenu resource={item}>
                        {() => (
                          <button
                            type="button"
                            className="home-update"
                            data-resource-id={item.resourceId}
                            onClick={() => onOpen(item)}
                          >
                            <span
                              className={`home-update-icon home-overview-kind--${item.kind}`}
                              aria-hidden="true"
                            >
                              <collection.icon
                                size={16}
                                strokeWidth={1.75}
                                focusable="false"
                              />
                            </span>
                            <span className="home-update-description">
                              <span className="home-update-title" title={title}>
                                {pendingTitles.has(item.resourceId) ? (
                                  <>
                                    <span className="sr-only">{title}</span>
                                    <span
                                      className="home-update-title-skeleton"
                                      aria-hidden="true"
                                      style={{ opacity: 1 - index * 0.12 }}
                                    >
                                      <span className="loading-fade" />
                                    </span>
                                  </>
                                ) : (
                                  title
                                )}
                                <span className="sr-only">
                                  {" "}
                                  ({collection.noun})
                                </span>
                              </span>
                              <span className="home-update-metadata">
                                Updated by {actor === "You" ? "you" : actor}
                                {time && (
                                  <>
                                    <span aria-hidden="true"> · </span>
                                    <time
                                      dateTime={item.updatedAt}
                                      title={new Date(
                                        item.updatedAt,
                                      ).toLocaleString()}
                                    >
                                      {time}
                                    </time>
                                  </>
                                )}
                              </span>
                            </span>
                            <span
                              className="home-update-chevron"
                              aria-hidden="true"
                            >
                              <ChevronRightIcon
                                size={16}
                                strokeWidth={1.75}
                                focusable="false"
                              />
                            </span>
                          </button>
                        )}
                      </ResourceItemMenu>
                    </li>
                  );
                })}
              </ul>
            ) : (
              <div className="home-updates-empty">
                <EmptyState
                  illustration="updates"
                  size="compact"
                  heading="h3"
                  title="No updates yet"
                  description="Updated sessions, memories, plans, and skills for this project appear here."
                />
              </div>
            )}
          </section>
        </div>
      </div>
      {overlay}
    </div>
  );
}
