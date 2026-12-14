import { productAction } from "../platform/desktop-usage.js";
import {
  CheckIcon,
  ChevronUpIcon,
  FileIcon,
  FolderIcon,
  HouseIcon,
  LayersIcon,
  MessagesSquareIcon,
  ScrollTextIcon,
} from "lucide-react";
import { ChecklistIcon, InboxIcon } from "@primer/octicons-react";
import React from "react";
import * as Popover from "@radix-ui/react-popover";
import { motion, useReducedMotion } from "motion/react";
import type { WorkspaceResource as Resource } from "../../types.js";
import type { Project, ProjectPage } from "../../types.js";
import { displayText } from "../library/resource-presentation.js";
import { spring } from "../../lib/springs.js";
import {
  useFluidHover,
  useRegisterFluidHoverItem,
} from "../../hooks/use-fluid-hover.js";
import { FluidHoverHighlight } from "../ui/fluid-hover-highlight.js";
import { ItemContextMenu, type ItemMenuAction } from "../ui/item-menu.js";
import type { LocalKind } from "../library/use-local-resources.js";

const sections = [
  { kind: "home", label: "Home", icon: HouseIcon },
  { kind: "inbox", label: "Inbox", icon: InboxIcon },
  { kind: "memory", label: "Memories", icon: LayersIcon },
  { kind: "skill", label: "Skills", icon: FileIcon },
  { kind: "session", label: "Sessions", icon: MessagesSquareIcon },
  { kind: "plan", label: "Plans", icon: ScrollTextIcon },
  { kind: "reviews", label: "Reviews", icon: ChecklistIcon },
] as const;
type NavigationSection = (typeof sections)[number];
type SidebarPage = ProjectPage | "inbox";
type QueueCount = {
  count: number;
  status: "open" | "pending";
  description: string;
};

export function projectLabel(project: Project): string {
  return displayText(
    project.role === "owner"
      ? project.name
      : (project.localName ?? project.name),
  );
}

type RegisterItem = ReturnType<typeof useFluidHover>["registerItem"];

function ProjectOption({
  project,
  selected,
  index,
  registerItem,
  onChoose,
  actions,
}: {
  project: Project;
  selected: boolean;
  index: number;
  registerItem: RegisterItem;
  onChoose: () => void;
  actions: ItemMenuAction[];
}) {
  const ref = React.useRef<HTMLButtonElement>(null);
  useRegisterFluidHoverItem(registerItem, index, ref);
  return (
    <ItemContextMenu
      actions={actions}
      label={`Actions for ${projectLabel(project)}`}
    >
      <button
        ref={ref}
        type="button"
        role="option"
        aria-selected={selected}
        tabIndex={selected ? 0 : -1}
        className="project-menu-item"
        onClick={onChoose}
      >
        <FolderIcon size={16} aria-hidden="true" />
        <span>{projectLabel(project)}</span>
        {selected && (
          <CheckIcon
            className="project-menu-selected"
            size={16}
            aria-hidden="true"
          />
        )}
      </button>
    </ItemContextMenu>
  );
}

export function ProjectPicker({
  projects,
  projectId,
  collapsed,
  onProjectChange,
  onEmptyAutoFocus,
  triggerRef,
  projectActions,
}: {
  projects: Project[];
  projectId: string;
  collapsed: boolean;
  onProjectChange: (id: string) => void;
  onEmptyAutoFocus: () => void;
  triggerRef?: React.RefObject<HTMLButtonElement | null>;
  projectActions?: (project: Project) => ItemMenuAction[];
}) {
  const selected = projects.find((p) => p.id === projectId);
  const label = selected ? projectLabel(selected) : "Select project";
  const [requestedOpen, setOpen] = React.useState(false);
  const hasProjects = projects.length > 0;
  const open = requestedOpen && hasProjects;
  const hadProjects = React.useRef(hasProjects);
  const [keyboard, setKeyboard] = React.useState(false);
  const reduced = useReducedMotion();
  const listRef = React.useRef<HTMLDivElement>(null);
  React.useLayoutEffect(() => {
    const becameEmpty = hadProjects.current && !hasProjects;
    hadProjects.current = hasProjects;
    if (!becameEmpty) return;
    setOpen(false);
    if (
      document.activeElement === document.body ||
      document.activeElement === triggerRef?.current ||
      listRef.current?.contains(document.activeElement)
    )
      onEmptyAutoFocus();
  }, [hasProjects, onEmptyAutoFocus, triggerRef]);
  const focusEdge = React.useRef<"first" | "last" | null>(null);
  const actionAfterClose = React.useRef<(() => void) | null>(null);
  const typeahead = React.useRef({ text: "", time: 0 });
  const listId = React.useId();
  const hover = useFluidHover(listRef, {
    axis: "y",
    isItemDisabled: (el) => el.matches(":disabled"),
  });
  const options = () =>
    Array.from(
      listRef.current?.querySelectorAll<HTMLButtonElement>("[role=option]") ??
        [],
    );
  const onKeys = (event: React.KeyboardEvent) => {
    if (
      !(event.target instanceof Node) ||
      !listRef.current?.contains(event.target)
    )
      return;
    const items = options(),
      index = items.indexOf(document.activeElement as HTMLButtonElement);
    if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
      event.preventDefault();
      const next =
        event.key === "Home"
          ? 0
          : event.key === "End"
            ? items.length - 1
            : (index + (event.key === "ArrowDown" ? 1 : -1) + items.length) %
              items.length;
      items[next]?.focus();
    } else if (
      event.key.length === 1 &&
      event.key !== " " &&
      !event.metaKey &&
      !event.ctrlKey &&
      !event.altKey
    ) {
      const now = performance.now();
      typeahead.current.text =
        (now - typeahead.current.time < 600 ? typeahead.current.text : "") +
        event.key.toLowerCase();
      typeahead.current.time = now;
      const query = Array.from(typeahead.current.text).every(
        (character) => character === typeahead.current.text[0],
      )
        ? typeahead.current.text[0]
        : typeahead.current.text;
      [...items.slice(index + 1), ...items.slice(0, index + 1)]
        .find((x) => x.textContent?.trim().toLowerCase().startsWith(query))
        ?.focus();
    }
  };
  const actions = (project: Project) =>
    (projectActions?.(project) ?? []).map((action) => ({
      ...action,
      onSelect: () => {
        setOpen(false);
        if (open && action.restoreFocus === false)
          actionAfterClose.current = action.onSelect;
        else action.onSelect();
      },
    }));
  return (
    <Popover.Root open={open} onOpenChange={setOpen}>
      <ItemContextMenu
        actions={selected ? actions(selected) : []}
        label={
          selected ? `Actions for ${projectLabel(selected)}` : "Project actions"
        }
      >
        <Popover.Trigger asChild>
          <button
            type="button"
            ref={triggerRef}
            role="combobox"
            aria-controls={open ? listId : undefined}
            aria-haspopup="listbox"
            aria-expanded={open}
            className="project-selector"
            data-selected={Boolean(selected)}
            disabled={!hasProjects}
            aria-label={
              collapsed ? "Select project: " + label : "Select project"
            }
            title={label}
            onPointerDown={() => setKeyboard(false)}
            onKeyDown={(event) => {
              setKeyboard(true);
              if (["ArrowDown", "ArrowUp", "Home", "End"].includes(event.key)) {
                event.preventDefault();
                focusEdge.current =
                  event.key === "Home"
                    ? "first"
                    : event.key === "End"
                      ? "last"
                      : null;
                setOpen(true);
              }
            }}
          >
            <FolderIcon
              className="project-selector-symbol"
              size={16}
              aria-hidden="true"
            />
            <span className="project-selector-label">{label}</span>
            <motion.span
              className="project-selector-chevron"
              initial={false}
              animate={{ rotate: open ? 180 : 0 }}
              transition={reduced || keyboard ? { duration: 0 } : spring.fast}
            >
              <ChevronUpIcon size={16} aria-hidden="true" />
            </motion.span>
          </button>
        </Popover.Trigger>
      </ItemContextMenu>
      <Popover.Portal>
        <Popover.Content
          className="project-menu"
          side="top"
          align="start"
          sideOffset={6}
          collisionPadding={12}
          aria-label="Project menu"
          onKeyDownCapture={() => setKeyboard(true)}
          onPointerDownCapture={() => setKeyboard(false)}
          onCloseAutoFocus={(event) => {
            const action = actionAfterClose.current;
            if (action) {
              actionAfterClose.current = null;
              event.preventDefault();
              action();
              return;
            }
            const focused = document.activeElement;
            if (
              focused &&
              focused !== document.body &&
              !listRef.current?.contains(focused)
            )
              event.preventDefault();
          }}
          onOpenAutoFocus={(event) => {
            event.preventDefault();
            const items = options();
            (focusEdge.current
              ? items[focusEdge.current === "last" ? items.length - 1 : 0]
              : (items.find(
                  (x) => x.getAttribute("aria-selected") === "true",
                ) ?? items[0])
            )?.focus();
            focusEdge.current = null;
          }}
        >
          <div
            id={listId}
            role="listbox"
            aria-label="Projects"
            className="project-menu-options"
            ref={listRef}
            onKeyDown={onKeys}
            {...hover.handlers}
          >
            <FluidHoverHighlight hover={hover} className="project-menu-hover" />
            {projects.map((project, index) => (
              <ProjectOption
                key={project.id}
                project={project}
                selected={project.id === projectId}
                index={index}
                registerItem={hover.registerItem}
                actions={actions(project)}
                onChoose={() => {
                  if (projectId && project.id !== projectId)
                    productAction()("project_switched");
                  onProjectChange(project.id);
                  setOpen(false);
                }}
              />
            ))}
          </div>
        </Popover.Content>
      </Popover.Portal>
    </Popover.Root>
  );
}

function Section({
  item,
  index,
  count,
  queueCount,
  selected,
  collapsed,
  disabled,
  registerItem,
  onNavigate,
}: {
  item: NavigationSection;
  index: number;
  count?: number;
  queueCount?: QueueCount;
  selected: boolean;
  collapsed: boolean;
  disabled: boolean;
  registerItem: RegisterItem;
  onNavigate: (kind: SidebarPage, keyboard: boolean) => void;
}) {
  const ref = React.useRef<HTMLButtonElement>(null);
  const descriptionId = React.useId();
  useRegisterFluidHoverItem(registerItem, index, ref);
  const Icon = item.icon;
  return (
    <button
      ref={ref}
      type="button"
      className="project-section"
      title={
        collapsed
          ? [item.label, queueCount?.description].filter(Boolean).join(" · ")
          : undefined
      }
      aria-label={collapsed || queueCount ? item.label : undefined}
      aria-describedby={queueCount ? descriptionId : undefined}
      aria-current={selected ? "page" : undefined}
      disabled={disabled}
      onClick={(event) => onNavigate(item.kind, event.detail === 0)}
    >
      <Icon
        className="project-section-icon"
        size={16}
        aria-hidden="true"
        focusable="false"
      />
      <span>{item.label}</span>
      {count !== undefined && (
        <small className="project-section-total">{count}</small>
      )}
      {queueCount && (
        <>
          <small
            className="project-section-badge"
            data-status={queueCount.status}
            aria-hidden="true"
          >
            {collapsed && queueCount.count > 99 ? "99+" : queueCount.count}
            {!collapsed && ` ${queueCount.status}`}
          </small>
          <span id={descriptionId} hidden>
            {queueCount.description}
          </span>
        </>
      )}
    </button>
  );
}

export function ProjectNavigation({
  projects,
  projectId,
  activeKind,
  resources,
  pendingCounts,
  inbox,
  reviewCount,
  onNavigate,
  collapsed,
}: {
  projects: Project[];
  projectId: string;
  activeKind: SidebarPage | null;
  resources: Resource[];
  pendingCounts: readonly LocalKind[];
  inbox?: { openCount?: number };
  reviewCount?: number;
  onNavigate: (kind: SidebarPage) => void;
  collapsed: boolean;
}) {
  const reduced = useReducedMotion(),
    selected = projects.find((project) => project.id === projectId);
  const visibleSections = sections.filter(
    (item) =>
      (inbox || item.kind !== "inbox") &&
      (reviewCount !== undefined || item.kind !== "reviews"),
  );
  const [instant, setInstant] = React.useState(true);
  const listRef = React.useRef<HTMLElement>(null);
  const hover = useFluidHover(listRef, {
    axis: "y",
    isItemDisabled: (el) => el.matches(":disabled"),
  });
  const activeIndex = visibleSections.findIndex(
    ({ kind }) => kind === activeKind && (kind === "inbox" || selected),
  );
  const openCount = inbox?.openCount;
  const queueCounts: Partial<Record<"inbox" | "reviews", QueueCount>> = {
    ...(openCount && {
      inbox: {
        count: openCount,
        status: "open",
        description: `${openCount} open ${openCount === 1 ? "message" : "messages"}`,
      },
    }),
    ...(reviewCount && {
      reviews: {
        count: reviewCount,
        status: "pending",
        description: `${reviewCount} pending ${reviewCount === 1 ? "review" : "reviews"}`,
      },
    }),
  };
  const counts = React.useMemo(() => {
    const result: Partial<Record<Resource["kind"], number>> = {};
    for (const r of resources)
      if (r.projectId === projectId && !r.deleted)
        result[r.kind] = (result[r.kind] ?? 0) + 1;
    return result;
  }, [resources, projectId]);
  return (
    <nav
      ref={listRef}
      className="project-sections"
      aria-label="Sidebar navigation"
      style={
        { "--active-index": Math.max(0, activeIndex) } as React.CSSProperties
      }
      {...hover.handlers}
    >
      <motion.div
        className="project-section-highlight"
        layout="position"
        layoutDependency={activeIndex}
        transition={reduced || instant ? { duration: 0 } : spring.moderate}
        aria-hidden="true"
        hidden={activeIndex < 0}
      />
      <FluidHoverHighlight hover={hover} className="project-hover-highlight" />
      {visibleSections.map((item, index) => (
        <Section
          key={item.kind}
          item={item}
          index={index}
          count={
            item.kind === "inbox" ||
            item.kind === "reviews" ||
            item.kind === "home" ||
            pendingCounts.some((kind) => kind === item.kind)
              ? undefined
              : (counts[item.kind] ?? 0)
          }
          queueCount={
            item.kind === "inbox" || item.kind === "reviews"
              ? queueCounts[item.kind]
              : undefined
          }
          selected={activeIndex === index}
          collapsed={collapsed}
          disabled={item.kind !== "inbox" && !selected}
          registerItem={hover.registerItem}
          onNavigate={(kind, keyboard) => {
            setInstant(keyboard);
            onNavigate(kind);
          }}
        />
      ))}
    </nav>
  );
}
