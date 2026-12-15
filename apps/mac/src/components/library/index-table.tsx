import {
  ArrowDownIcon,
  ArrowUpIcon,
  CircleCheckIcon,
  ClockIcon,
  FileIcon,
  FolderIcon,
  SquareTerminalIcon,
  UserIcon,
} from "lucide-react";
import React, {
  useCallback,
  useEffect,
  useId,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { flushSync } from "react-dom";
import type { ProjectResource as Resource } from "../../types.js";
import {
  agentOf,
  creditedMember,
  locationOf,
  type IndexColumn,
  type IndexPage,
  type IndexSort,
  type IndexSortDirection,
} from "./index-pages.js";
import { ItemMenuButton } from "../ui/item-menu.js";
import { useMemberPhoto } from "../access/member-names.js";
import { ResourceItemMenu } from "./resource-menu.js";
import type { IndexStatus } from "../skills/skill-status.js";
import { SourceLabel, sourceName } from "../projects/source-label.js";
import { UpdatedTime } from "../ui/updated-time.js";
import type { SkillSummaries } from "../skills/use-skill-summaries.js";
import { useHoverPreview } from "../ui/use-hover-preview.js";
import "./index-table.css";

const PEEK_ROOM = 144;
const OVERSCAN = 20;
const ROW_HEIGHT = 44;

const headings: Record<
  IndexColumn,
  {
    sort?: IndexSort;
    label: (page: IndexPage) => string;
    icon: typeof FileIcon;
    className?: string;
  }
> = {
  agent: {
    label: () => "Agent",
    icon: SquareTerminalIcon,
    className: "index-table-agent-heading",
  },
  repository: {
    sort: "repository",
    label: () => "Repository",
    icon: FolderIcon,
  },
  person: {
    sort: "author",
    label: (page) => page.person.label,
    icon: UserIcon,
    className: "index-table-person-heading",
  },
  updated: {
    sort: "updated",
    label: () => "Updated",
    icon: ClockIcon,
    className: "index-table-updated",
  },
  status: { sort: "status", label: () => "Status", icon: CircleCheckIcon },
};

function Person({ id, name }: { id: string; name: string }) {
  const photo = useMemberPhoto(id);
  return (
    <span className="index-table-person" title={name}>
      <span className="index-table-avatar" aria-hidden="true">
        {name.trim().charAt(0).toLocaleUpperCase() || "?"}
        {photo && (
          <img
            key={photo}
            src={photo}
            alt=""
            width={20}
            height={20}
            loading="lazy"
            onError={(event) => {
              event.currentTarget.hidden = true;
            }}
          />
        )}
      </span>
      <span className="index-table-person-name">{name}</span>
    </span>
  );
}

function IndexStatusPill({ status }: { status: IndexStatus }) {
  return (
    <span className="index-status-pill" data-tone={status.tone}>
      <status.icon size={12} aria-hidden="true" />
      {status.label}
    </span>
  );
}

export function SkillPeek({
  skill,
  summary,
}: {
  skill: Resource;
  summary: SkillSummaries[string] | undefined;
}) {
  return (
    <>
      {summary === undefined ? (
        <span
          className="index-table-peek-loading loading-fade"
          aria-hidden="true"
        >
          <span />
          <span />
        </span>
      ) : summary?.description ? (
        <span className="index-table-peek-description">
          {summary.description}
        </span>
      ) : (
        <span className="index-table-peek-empty">No description</span>
      )}
      {skill.global && (
        <span className="index-table-peek-origin">From your global skills</span>
      )}
    </>
  );
}

interface RowSpan {
  start: number;
  end: number;
  height: number;
}

interface RowEvents {
  open: (id: string) => void;
  intent: (resource: Resource) => void;
  focus: (resource: Resource) => void;
  peek: (id: string, hover?: boolean) => void;
  unpeek: () => void;
  menu: (id: string, open: boolean) => void;
}

const rowOf = (element: Element | null | undefined) =>
  element
    ?.closest("tr")
    ?.querySelector("[data-resource-id]")
    ?.getAttribute("data-resource-id") ?? undefined;

export function IndexTable({
  page,
  resources,
  user,
  memberName,
  statusOf,
  displayTitle,
  showRepository,
  showPerson,
  sort,
  direction,
  busy,
  focusResource,
  onOpen,
  onRowIntent,
  peek: peekContent,
  titleTrailing,
  titleDetail,
}: {
  page: IndexPage;
  resources: Resource[];
  user: string | null;
  memberName: (id: string) => string;
  statusOf: (resource: Resource) => IndexStatus | null;
  displayTitle: (resource: Resource) => string;
  showRepository: boolean;
  showPerson: boolean;
  sort: IndexSort;
  direction: IndexSortDirection;
  busy?: boolean;
  focusResource?: string;
  onOpen: (id: string) => void;
  onRowIntent?: (resource: Resource) => void;
  peek: (resource: Resource) => React.ReactNode;
  titleTrailing?: (resource: Resource) => React.ReactNode;
  titleDetail?: (resource: Resource) => string | undefined;
}) {
  const peekId = useId();
  const [peek, preview] = useHoverPreview<string>();
  const card = useRef<HTMLDivElement>(null);
  const [menu, setMenu] = useState<string>();
  const body = useRef<HTMLTableSectionElement>(null);
  const count = resources.length;
  const [span, setSpan] = useState<RowSpan>(() => ({
    start: 0,
    end: Math.min(count, Math.ceil(window.innerHeight / ROW_HEIGHT) + OVERSCAN),
    height: ROW_HEIGHT,
  }));
  const committedSpan = useRef(span);
  useLayoutEffect(() => {
    committedSpan.current = span;
  }, [span]);
  const [held, setHeld] = useState<string>();
  useEffect(() => {
    const release = ({ target }: FocusEvent) => {
      if (
        target instanceof Element &&
        !body.current?.contains(target) &&
        !target.closest('[role="menu"], [role="dialog"]')
      )
        setHeld(undefined);
    };
    document.addEventListener("focusin", release);
    return () => document.removeEventListener("focusin", release);
  }, []);
  const latest = useRef({ menu, onOpen, onRowIntent });
  useLayoutEffect(() => {
    latest.current = { menu, onOpen, onRowIntent };
  });
  const events = useMemo<RowEvents>(
    () => ({
      open: (id) => latest.current.onOpen(id),
      intent: (resource) => latest.current.onRowIntent?.(resource),
      focus: (resource) => {
        setHeld(resource.resourceId);
        latest.current.onRowIntent?.(resource);
      },
      peek: (id, hover) => {
        if (latest.current.menu === undefined) preview.show(id, hover);
      },
      unpeek: preview.leave,
      menu: (id, open) => {
        if (open) {
          preview.hide();
          setHeld(id);
        }
        setMenu((current) =>
          open ? id : current === id ? undefined : current,
        );
      },
    }),
    [preview],
  );
  const update = useCallback(
    (fromScroll = false) => {
      const rows = body.current;
      const view = rows?.closest(".resource-index-body");
      if (!rows || !view) return;
      const height =
        rows
          .querySelector(":scope > tr[aria-rowindex]")
          ?.getBoundingClientRect().height || ROW_HEIGHT;
      const top =
        rows.getBoundingClientRect().top - view.getBoundingClientRect().top;
      const first = Math.max(0, Math.floor(-top / height));
      const last = Math.min(
        count,
        Math.ceil((view.clientHeight - top) / height),
      );
      const start = Math.min(count, Math.max(0, first - OVERSCAN));
      const end = Math.max(0, Math.min(count, last + OVERSCAN));
      const setVisibleSpan = () =>
        setSpan((span) =>
          span.start === start && span.end === end && span.height === height
            ? span
            : { start, end, height },
        );
      const committed = committedSpan.current;
      // A jump can overtake the mounted rows before React's next commit.
      if (fromScroll && (first < committed.start || last > committed.end))
        flushSync(setVisibleSpan);
      else setVisibleSpan();
    },
    [count],
  );
  const rowFor = (id: string | undefined) =>
    id === undefined
      ? undefined
      : body.current
          ?.querySelector(`[data-resource-id="${CSS.escape(id)}"]`)
          ?.closest("tr");
  const previous = useRef(resources);
  useLayoutEffect(() => {
    const before = previous.current;
    previous.current = resources;
    const view = body.current?.closest(".resource-index-body");
    const focused = document.activeElement;
    const id =
      menu ??
      (focused && body.current?.contains(focused) ? rowOf(focused) : undefined);
    const row = rowFor(id);
    if (!view || !row) return;
    const from = before.findIndex(({ resourceId }) => resourceId === id);
    const to = resources.findIndex(({ resourceId }) => resourceId === id);
    if (from < 0 || from === to) return;
    const { top, height } = row.getBoundingClientRect();
    const moved = (to - from) * height;
    const bounds = view.getBoundingClientRect();
    if (top - moved < bounds.bottom && top - moved + height > bounds.top)
      view.scrollTop += moved;
  }, [resources, menu]);
  useLayoutEffect(() => {
    rowFor(focusResource)?.scrollIntoView({ block: "nearest" });
  }, [focusResource]);
  useLayoutEffect(() => update(), [update, resources]);
  useLayoutEffect(() => {
    const table = body.current?.closest("table");
    const view = table?.closest(".resource-index-body");
    const head = view?.querySelector<HTMLElement>(":scope > .index-head");
    if (!table || !view || !head) return;
    const stick = () => {
      const bottom =
        parseFloat(getComputedStyle(head).top) +
        head.offsetHeight +
        table.clientTop;
      table.style.setProperty("--index-head-bottom", `${bottom}px`);
      table.style.setProperty(
        "--index-rows-top",
        `${parseFloat(getComputedStyle(view).paddingTop) + bottom + (table.tHead?.offsetHeight ?? 0)}px`,
      );
    };
    stick();
    const resize = new ResizeObserver(stick);
    resize.observe(head, { box: "border-box" });
    return () => resize.disconnect();
  }, []);
  useEffect(() => {
    const view = body.current?.closest(".resource-index-body");
    if (!view) return;
    const onScroll = () => update(true);
    view.addEventListener("scroll", onScroll, { passive: true });
    const resize = new ResizeObserver(() => update());
    resize.observe(view);
    return () => {
      view.removeEventListener("scroll", onScroll);
      resize.disconnect();
    };
  }, [update]);
  useLayoutEffect(() => {
    const tip = card.current;
    const row = rowFor(peek);
    const name = row?.querySelector(".index-table-open");
    const head = body.current?.closest("table")?.querySelector("thead th");
    const view = body.current?.closest(".resource-index-body");
    if (!tip || !row || !name || !head || !view) return;
    const place = () => {
      const { top, bottom } = row.getBoundingClientRect();
      const end = view.getBoundingClientRect().bottom;
      const below = top + row.cells[0].clientHeight - 4;
      const above =
        bottom + PEEK_ROOM > end ||
        (below + tip.offsetHeight > end &&
          top - head.getBoundingClientRect().bottom > end - bottom);
      tip.dataset.side = above ? "above" : "below";
      tip.style.left = `${name.getBoundingClientRect().left}px`;
      tip.style.top = `${above ? top + 4 - tip.offsetHeight : below}px`;
    };
    place();
    const resize = new ResizeObserver(place);
    resize.observe(tip);
    resize.observe(view);
    return () => resize.disconnect();
  }, [peek, resources]);
  const SortArrow = direction === "asc" ? ArrowUpIcon : ArrowDownIcon;
  const heading = (
    key: IndexSort | undefined,
    label: string,
    Glyph: typeof FileIcon,
    className?: string,
  ) => (
    <th
      key={label}
      scope="col"
      className={className}
      aria-sort={
        key && sort === key
          ? direction === "asc"
            ? "ascending"
            : "descending"
          : undefined
      }
    >
      <span className="index-table-heading">
        <Glyph size={14} aria-hidden="true" />
        <span className="index-table-heading-label">{label}</span>
        {key && sort === key && <SortArrow size={12} aria-hidden="true" />}
      </span>
    </th>
  );
  const columns = useMemo(
    () =>
      page.columns.filter(
        (column) =>
          (column !== "repository" || showRepository) &&
          (column !== "person" || showPerson),
      ),
    [page, showRepository, showPerson],
  );
  const start = Math.min(span.start, count);
  const end = Math.min(span.end, count);
  const pinned = [held, menu, focusResource].flatMap((id) => {
    if (id === undefined) return [];
    const index = resources.findIndex(({ resourceId }) => resourceId === id);
    return index >= 0 && (index < start || index >= end) ? [index] : [];
  });
  const drawn = [
    ...new Set(pinned),
    ...Array.from({ length: end - start }, (_, offset) => start + offset),
  ].sort((a, b) => a - b);
  const rows: React.ReactNode[] = [];
  const gap = (from: number, to: number) =>
    to > from &&
    rows.push(
      <tr key={`gap-${from}`} className="index-table-spacer" aria-hidden="true">
        <td style={{ height: (to - from) * span.height }} />
      </tr>,
    );
  let next = 0;
  let peeked: Resource | undefined;
  for (const index of drawn) {
    gap(next, index);
    const resource = resources[index];
    const id = resource.resourceId;
    if (id === peek) peeked = resource;
    const person = showPerson
      ? creditedMember(page, resource, user)
      : undefined;
    rows.push(
      <IndexRow
        key={id}
        index={index}
        resource={resource}
        title={displayTitle(resource)}
        titleDetail={titleDetail?.(resource)}
        status={statusOf(resource)}
        trailing={titleTrailing?.(resource)}
        person={person}
        personName={person === undefined ? undefined : memberName(person)}
        columns={columns}
        menuOpen={menu === id}
        peekId={id === peek ? peekId : undefined}
        events={events}
      />,
    );
    next = index + 1;
  }
  gap(next, count);
  return (
    <>
      <table
        className="index-table"
        data-kind={page.kind}
        aria-busy={busy}
        aria-rowcount={count + 1}
      >
        <colgroup>
          <col />
          {columns.map((column) => (
            <col key={column} className={`index-table-col-${column}`} />
          ))}
          <col className="index-table-col-actions" />
        </colgroup>
        <thead>
          <tr aria-rowindex={1}>
            {heading("title", page.title, FileIcon)}
            {columns.map((column) => {
              const { sort: key, label, icon, className } = headings[column];
              return heading(key, label(page), icon, className);
            })}
            <th scope="col">
              <span className="sr-only">Actions</span>
            </th>
          </tr>
        </thead>
        <tbody ref={body}>{rows}</tbody>
      </table>
      {peeked && (
        <div
          ref={card}
          id={peekId}
          className="ui-preview-card index-table-peek"
          role="tooltip"
        >
          {peekContent(peeked)}
        </div>
      )}
    </>
  );
}

const IndexRow = React.memo(function IndexRow({
  index,
  resource,
  title,
  titleDetail,
  status,
  trailing,
  person,
  personName,
  columns,
  menuOpen,
  peekId,
  events,
}: {
  index: number;
  resource: Resource;
  title: string;
  titleDetail?: string;
  status: IndexStatus | null;
  trailing: React.ReactNode;
  person?: string;
  personName?: string;
  columns: IndexColumn[];
  menuOpen: boolean;
  peekId?: string;
  events: RowEvents;
}) {
  const id = resource.resourceId;
  const rowLabel = titleDetail ? `${title}, ${resource.logicalPath}` : title;
  const location = locationOf(resource);
  useEffect(() => {
    if (!menuOpen) return;
    return () => events.menu(id, false);
  }, [menuOpen, id, events]);
  const cell = (column: IndexColumn) => {
    switch (column) {
      case "agent": {
        const agent = agentOf(resource);
        return (
          <td
            key={column}
            className="index-table-agent"
            title={agent && sourceName(agent)}
          >
            {agent && <SourceLabel source={agent} />}
          </td>
        );
      }
      case "repository":
        return (
          <td key={column} className="index-table-repository">
            {resource.repositoryName && (
              <span
                className="index-table-repository-label"
                title={resource.repositoryName}
                aria-label={`Repository: ${resource.repositoryName}`}
              >
                <FolderIcon size={12} aria-hidden="true" />
                <span>{resource.repositoryName}</span>
              </span>
            )}
          </td>
        );
      case "person":
        return (
          <td key={column}>
            {person !== undefined && (
              <Person id={person} name={personName ?? person} />
            )}
          </td>
        );
      case "updated":
        return (
          <td key={column} className="index-table-updated">
            <UpdatedTime value={resource.updatedAt} now={new Date()} />
          </td>
        );
      case "status":
        return (
          <td key={column}>{status && <IndexStatusPill status={status} />}</td>
        );
    }
  };
  return (
    <ResourceItemMenu
      resource={resource}
      flat
      onOpenChange={(open) => events.menu(id, open)}
    >
      {(actions) => (
        <tr
          aria-rowindex={index + 2}
          onClick={() => events.open(id)}
          onPointerEnter={() => {
            events.intent(resource);
            events.peek(id, true);
          }}
          onPointerLeave={events.unpeek}
          onFocus={() => events.focus(resource)}
          onKeyUp={(event) => {
            if (event.key === "Tab") events.peek(id);
          }}
          onBlur={(event) => {
            if (!event.currentTarget.contains(event.relatedTarget))
              events.unpeek();
          }}
        >
          <th scope="row" className="index-table-name">
            <span className="index-table-name-content">
              <location.icon
                size={14}
                className="index-table-leading"
                aria-label={location.label}
              />
              <button
                type="button"
                className="index-table-open"
                data-resource-id={id}
                title={resource.title}
                aria-label={titleDetail ? rowLabel : undefined}
                aria-describedby={peekId}
                onClick={(event) => {
                  event.stopPropagation();
                  events.open(id);
                }}
              >
                {title}
              </button>
              {trailing}
              {titleDetail && (
                <span
                  className="index-table-name-detail"
                  title={resource.logicalPath}
                  aria-hidden="true"
                >
                  {titleDetail}
                </span>
              )}
            </span>
          </th>
          {columns.map(cell)}
          <td
            className="index-table-actions"
            onClick={(event) => event.stopPropagation()}
          >
            {actions.length > 0 && (
              <ItemMenuButton
                actions={actions}
                label={`Actions for ${rowLabel}`}
                onOpenChange={(open) => events.menu(id, open)}
              />
            )}
          </td>
        </tr>
      )}
    </ResourceItemMenu>
  );
});
