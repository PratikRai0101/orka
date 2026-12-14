import {
  BookMarkedIcon,
  ChevronDownIcon,
  CloudIcon,
  FolderIcon,
  MessagesSquareIcon,
  SettingsIcon,
  TriangleAlertIcon,
  UsersIcon,
  ZapIcon,
} from "lucide-react";
import React, { useEffect, useId, useRef, useState } from "react";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import type { IconGlyph } from "../ui/icons.js";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
} from "../ui/onboarding/shell.js";
import { useOnboardingToast } from "../ui/onboarding/toast.js";
import {
  destinationCandidates,
  nothingShared,
  shareFor,
  shareKinds,
  type DiscoveredProject,
  type OnboardingDraft,
  type ShareChoice,
  type ShareKind,
  type ShareTo,
} from "./model.js";
import "./sharing.css";

const kinds: Record<
  ShareKind,
  { label: string; icon: IconGlyph; detail: "sessions" | "skills" | "memories" }
> = {
  session: { label: "Sessions", icon: MessagesSquareIcon, detail: "sessions" },
  skill: { label: "Skills", icon: ZapIcon, detail: "skills" },
  memory: { label: "Memories", icon: BookMarkedIcon, detail: "memories" },
};
const places: Record<ShareTo, { label: string; icon: IconGlyph }> = {
  private: { label: "Private cloud", icon: CloudIcon },
  team: { label: "Team shared", icon: UsersIcon },
};
const choiceNames = {
  session: "sharing_sessions",
  skill: "sharing_skills",
  memory: "sharing_memories",
} as const;

function Tile({ kind, bars }: { kind: ShareKind; bars: [number, number] }) {
  const Icon = kinds[kind].icon;
  return (
    <div className="ob-flow__tile">
      <span>
        <Icon size={16} strokeWidth={1.75} />
      </span>
      <p>
        <i style={{ width: bars[0] }} />
        <i style={{ width: bars[1] }} />
      </p>
    </div>
  );
}

export function SharingVisual() {
  return (
    <div className="ob-flow">
      <i className="ob-flow__line ob-flow__line--private" />
      <i className="ob-flow__line ob-flow__line--skills" />
      <i className="ob-flow__line ob-flow__line--memories" />
      <i className="ob-flow__boundary" />
      <div className="ob-flow__row">
        <Tile kind="session" bars={[88, 56]} />
        <Tile kind="skill" bars={[64, 80]} />
        <Tile kind="memory" bars={[96, 48]} />
      </div>
      <span className="ob-flow__private">
        <CloudIcon size={16} strokeWidth={1.75} />
      </span>
      <i className="ob-flow__dot ob-flow__dot--skills" />
      <i className="ob-flow__dot ob-flow__dot--memories" />
      <div className="ob-flow__team">
        <div className="ob-flow__team-head">
          <span>
            <UsersIcon size={14} strokeWidth={1.75} />
          </span>
          <i />
          <p>
            <b />
            <b />
            <b />
          </p>
        </div>
        <div className="ob-flow__row">
          <div className="ob-flow__slot" />
          <Tile kind="skill" bars={[64, 80]} />
          <Tile kind="memory" bars={[96, 48]} />
        </div>
      </div>
    </div>
  );
}

function Destination({
  project,
  draft,
  locked,
  onChoose,
}: {
  project: DiscoveredProject;
  draft: OnboardingDraft;
  locked: boolean;
  onChoose: (id: string) => void;
}) {
  const [open, setOpen] = useState(false);
  const box = useRef<HTMLDivElement>(null);
  const trigger = useRef<HTMLButtonElement>(null);
  const menu = useId();
  const match = draft.matches?.[project.path];
  const candidates = destinationCandidates(draft, project.path);
  const choice = match?.connectedId ?? draft.choices?.[project.path] ?? "new";
  const chosen = candidates.find(({ id }) => id === choice);
  const name = chosen?.name ?? match?.connectedName ?? "New project";
  useEffect(() => {
    if (!open) return;
    const close = (event: PointerEvent) => {
      if (!box.current?.contains(event.target as Node)) setOpen(false);
    };
    document.addEventListener("pointerdown", close);
    box.current
      ?.querySelector<HTMLElement>('[aria-checked="true"]')
      ?.focus({ preventScroll: true });
    return () => document.removeEventListener("pointerdown", close);
  }, [open]);
  const items = [
    ...candidates.map(({ id, name, role }) => ({
      id,
      label: `${name} · ${role === "owner" ? "Owner" : "Teammate"}`,
    })),
    { id: "new", label: "Create a separate project" },
  ];
  const move = (event: React.KeyboardEvent<HTMLDivElement>) => {
    if (event.key === "Escape") {
      event.stopPropagation();
      setOpen(false);
      trigger.current?.focus();
      return;
    }
    const step =
      event.key === "ArrowDown" ? 1 : event.key === "ArrowUp" ? -1 : 0;
    if (!step) return;
    event.preventDefault();
    const options = [
      ...event.currentTarget.querySelectorAll<HTMLElement>("button"),
    ];
    const at = options.indexOf(document.activeElement as HTMLElement);
    options[(at + step + options.length) % options.length]?.focus();
  };
  return (
    <div className="ob-match" ref={box}>
      <span className="ob-share__icon">
        <FolderIcon size={16} strokeWidth={1.75} aria-hidden="true" />
      </span>
      <p className="ob-match__text">
        <strong>{project.name}</strong>
        <span title={project.path}>{project.displayPath}</span>
      </p>
      <div className="ob-match__goes">
        <span>Goes to</span>
        <button
          type="button"
          ref={trigger}
          className="ob-match__pill"
          aria-haspopup="menu"
          aria-expanded={open}
          aria-controls={open ? menu : undefined}
          aria-label={`${project.name} goes to ${name}`}
          disabled={locked || Boolean(match?.connectedId)}
          onClick={() => setOpen((value) => !value)}
        >
          <span>{name}</span>
          <ChevronDownIcon size={14} strokeWidth={1.75} aria-hidden="true" />
        </button>
      </div>
      {open && (
        <div
          className="ob-match__menu"
          id={menu}
          role="menu"
          tabIndex={-1}
          aria-label={`Where ${project.name} goes`}
          onKeyDown={move}
        >
          {items.map(({ id, label }) => (
            <button
              key={id}
              type="button"
              role="menuitemradio"
              aria-checked={id === choice}
              onClick={() => {
                onboardingEvents.control("sharing", "project_destination");
                onChoose(id);
                setOpen(false);
                trigger.current?.focus();
              }}
            >
              {label}
            </button>
          ))}
        </div>
      )}
    </div>
  );
}

function Types({
  choice,
  only,
  compact,
  project,
  disabled,
  onShare,
}: {
  choice: ShareChoice;
  only?: ShareTo;
  compact?: boolean;
  project?: string;
  disabled: boolean;
  onShare: (kind: ShareKind, change: Partial<ShareChoice[ShareKind]>) => void;
}) {
  const suffix = project ? ` for ${project}` : "";
  return (
    <ul
      className={`ob-share__list${compact ? " ob-share__list--compact" : ""}`}
    >
      {shareKinds.map((kind) => {
        const { label, icon: Icon } = kinds[kind];
        const { on, to } = choice[kind];
        const pick = (next: ShareTo) => {
          onboardingEvents.control(
            "sharing",
            "destination",
            next === "team" ? "team_shared" : "private",
          );
          onShare(kind, { to: next });
        };
        return (
          <li key={kind} className="ob-share__row" data-off={!on || undefined}>
            <span className="ob-share__icon">
              <Icon size={16} strokeWidth={1.75} aria-hidden="true" />
            </span>
            <span className="ob-share__label">{label}</span>
            {only ? (
              <span className="ob-chooser ob-chooser--one">
                <span className="ob-chooser__option" data-chosen>
                  {React.createElement(places[only].icon, {
                    size: 12,
                    strokeWidth: 1.75,
                    "aria-hidden": true,
                  })}
                  {places[only].label}
                </span>
              </span>
            ) : (
              <div
                className="ob-chooser"
                role="radiogroup"
                tabIndex={-1}
                aria-label={`Where ${label.toLowerCase()} go${suffix}`}
                onKeyDown={(event) => {
                  if (!event.key.startsWith("Arrow")) return;
                  event.preventDefault();
                  pick(to === "team" ? "private" : "team");
                  const group = event.currentTarget;
                  requestAnimationFrame(() =>
                    group
                      .querySelector<HTMLElement>('[aria-checked="true"]')
                      ?.focus(),
                  );
                }}
              >
                {(["private", "team"] as const).map((place) => {
                  const Place = places[place].icon;
                  return (
                    <button
                      key={place}
                      type="button"
                      role="radio"
                      className="ob-chooser__option"
                      aria-checked={to === place}
                      data-chosen={to === place || undefined}
                      tabIndex={to === place ? 0 : -1}
                      disabled={!on || disabled}
                      onClick={() => to !== place && pick(place)}
                    >
                      <Place size={12} strokeWidth={1.75} aria-hidden="true" />
                      {places[place].label}
                    </button>
                  );
                })}
              </div>
            )}
            <button
              type="button"
              role="switch"
              className="ob-toggle"
              aria-checked={on}
              aria-label={`Share ${label.toLowerCase()}${suffix}`}
              disabled={disabled}
              onClick={() => {
                onboardingEvents.control(
                  "sharing",
                  "type_toggle",
                  kinds[kind].detail,
                );
                onShare(kind, { on: !on });
              }}
            >
              <i />
            </button>
          </li>
        );
      })}
    </ul>
  );
}

export function SharingStep({
  draft,
  projects,
  busy,
  failed,
  onShare,
  onPerProject,
  onDestination,
  onContinue,
  onBack,
}: {
  draft: OnboardingDraft;
  projects: DiscoveredProject[];
  busy: boolean;
  failed: boolean;
  onShare: (
    kind: ShareKind,
    change: Partial<ShareChoice[ShareKind]>,
    path?: string,
  ) => void;
  onPerProject: (perProject: boolean) => void;
  onDestination: (path: string, id: string) => void;
  onContinue: () => void;
  onBack: () => void;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  const step = useOnboardingStep("sharing");
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
  }, []);
  const toast = useOnboardingToast();
  useEffect(() => {
    if (failed)
      toast.show({ kind: "other", message: "Couldn’t save your choices." });
  }, [failed, toast]);
  const solo = draft.setup === "solo";
  const only: ShareTo | undefined =
    draft.privateCloud === false ? "team" : solo ? "private" : undefined;
  const paths = projects.map(({ path }) => path);
  const returning = (draft.catalog?.length ?? 0) > 0;
  const each = Boolean(draft.perProject);
  const locked = Boolean(draft.at);
  return (
    <OnboardingShell
      dot={2}
      title={solo ? "What should Thencee sync?" : "What should your team see?"}
      titleRef={heading}
      headline={"You decide\nwhat gets shared"}
      visual={<SharingVisual />}
      footer={
        <OnboardingFooter
          onBack={() => {
            onboardingEvents.control("sharing", "back");
            onBack();
          }}
          backDisabled={busy || locked}
        >
          <OnboardingButton
            variant="primary"
            disabled={busy}
            onClick={() => {
              onboardingEvents.control("sharing", "continue");
              const all = each
                ? paths.map((path) => shareFor(draft, path))
                : [shareFor(draft)];
              for (const kind of shareKinds) {
                const on = all.filter((choice) => choice[kind].on);
                onboardingEvents.choice(
                  choiceNames[kind],
                  !on.length
                    ? "off"
                    : on.some((choice) => choice[kind].to === "team")
                      ? "team_shared"
                      : "private",
                );
              }
              step.completed();
              onContinue();
            }}
          >
            Connect agents
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      <div className="ob-share">
        {nothingShared(draft, paths) && (
          <div className="ob-share__off" role="status">
            <TriangleAlertIcon
              size={18}
              strokeWidth={1.75}
              aria-hidden="true"
            />
            <p>
              <strong>Sharing is off</strong>
              <span>
                Agents you connect will have no library to use. Turn on at least
                one.
              </span>
            </p>
          </div>
        )}
        {returning &&
          projects.map((project) => (
            <Destination
              key={project.path}
              project={project}
              draft={draft}
              locked={locked}
              onChoose={(id) => onDestination(project.path, id)}
            />
          ))}
        {each ? (
          <div className="ob-share__groups">
            {projects.map((project) => (
              <section key={project.path} aria-label={project.name}>
                <h2>{project.name}</h2>
                <Types
                  compact
                  only={only}
                  project={project.name}
                  choice={shareFor(draft, project.path)}
                  disabled={busy}
                  onShare={(kind, change) =>
                    onShare(kind, change, project.path)
                  }
                />
              </section>
            ))}
          </div>
        ) : (
          <Types
            only={only}
            choice={shareFor(draft)}
            disabled={busy}
            onShare={(kind, change) => onShare(kind, change)}
          />
        )}
        <button
          type="button"
          className="ob-share__mode"
          disabled={busy}
          onClick={() => {
            onboardingEvents.control(
              "sharing",
              "per_project",
              each ? "off" : "on",
            );
            onPerProject(!each);
          }}
        >
          <SettingsIcon size={12} strokeWidth={1.75} aria-hidden="true" />
          {each ? "Same for all projects" : "Set per project"}
        </button>
      </div>
    </OnboardingShell>
  );
}
