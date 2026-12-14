import {
  CheckIcon,
  MousePointer2Icon,
  ShieldCheckIcon,
  StarIcon,
} from "lucide-react";
import React, { useEffect, useRef, useState } from "react";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
} from "../ui/onboarding/shell.js";
import { useOnboardingToast } from "../ui/onboarding/toast.js";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import { SetupVisual } from "./intro-visuals.js";
import type { PendingInvite } from "./model.js";
import "./intro.css";

const benefits = [
  [ShieldCheckIcon, "Shared memories"],
  [MousePointer2Icon, "Teammates’ sessions your agent can read"],
  [StarIcon, "Team skills, suggested as you work"],
] as const;
const own = [
  {
    value: "team",
    title: "With my team",
    line: "Share your library with teammates and their agents.",
  },
  {
    value: "solo",
    title: "Just for me",
    line: "Keep your library in sync across your own agents.",
  },
] as const;
const places = ["first", "second", "third"] as const;

function invitation({ inviterName, members = 0 }: PendingInvite) {
  const team = `${members} ${members === 1 ? "teammate" : "teammates"}`;
  return inviterName ? `Invited by ${inviterName} · ${team}` : team;
}

function Choice({
  value,
  selected,
  focusable,
  title,
  line,
  onSelect,
  children,
}: {
  value: string;
  selected: boolean;
  focusable: boolean;
  title: string;
  line: string;
  onSelect: () => void;
  children?: React.ReactNode;
}) {
  return (
    <button
      type="button"
      role="radio"
      className="ob-choice"
      data-choice={value}
      aria-checked={selected}
      tabIndex={focusable ? 0 : -1}
      onClick={onSelect}
    >
      <span className="ob-choice__radio" aria-hidden="true">
        {selected && <CheckIcon size={10} strokeWidth={1.75} />}
      </span>
      <span className="ob-choice__text">
        <span className="ob-choice__head">
          <span className="ob-choice__title">{title}</span>
          <span className="ob-choice__line">{line}</span>
        </span>
        {children}
      </span>
    </button>
  );
}

export function SetupStep({
  invites,
  saved,
  busy,
  onChoose,
  onJoin,
  onBack,
}: {
  invites: PendingInvite[] | null;
  saved?: "team" | "solo";
  busy: boolean;
  onChoose: (setup: "team" | "solo") => Promise<boolean>;
  onJoin: (projectId: string) => Promise<boolean>;
  onBack: () => void;
}) {
  const [choice, setChoice] = useState<string>(saved ?? "");
  const touched = useRef(Boolean(saved));
  const heading = useRef<HTMLHeadingElement>(null);
  const list = useRef<HTMLDivElement>(null);
  const active = useRef(true);
  const toast = useOnboardingToast();
  const step = useOnboardingStep("setup");
  const found = invites ?? [];
  const invited = found.length > 0;
  useEffect(() => {
    active.current = true;
    heading.current?.focus();
    return () => {
      active.current = false;
    };
  }, []);
  const first = found[0]?.projectId;
  useEffect(() => {
    if (first && !touched.current) setChoice(first);
  }, [first]);
  const invite = found.find((row) => row.projectId === choice);
  const values = [...found.map((row) => row.projectId), "team", "solo"];
  const select = (value: string) => {
    touched.current = true;
    toast.clear();
    setChoice(value);
    if (value === "team" || value === "solo")
      onboardingEvents.control(
        "setup",
        value === "team" ? "setup_team" : "setup_solo",
      );
    else
      onboardingEvents.control(
        "setup",
        "invite_option",
        places[found.findIndex((row) => row.projectId === value)] ?? "none",
      );
  };
  const proceed = async () => {
    if (busy || !choice) return;
    toast.clear();
    onboardingEvents.control("setup", "continue");
    step.completeOnLeave();
    const done = invite
      ? await onJoin(invite.projectId)
      : await onChoose(choice === "solo" ? "solo" : "team");
    if (done) {
      onboardingEvents.choice(
        "setup",
        invite ? "invited" : choice === "solo" ? "solo" : "team",
      );
      return;
    }
    step.stay();
    if (active.current)
      toast.show({
        kind: invite ? "join" : "other",
        message: invite
          ? `Couldn’t join ${invite.projectName}.`
          : "Couldn’t save your choice.",
        sticky: true,
        action: { label: "Try again", onClick: () => void proceed() },
      });
  };
  const options = (compact: boolean) =>
    own.map(({ value, title, line }) => (
      <Choice
        key={value}
        value={value}
        selected={choice === value}
        focusable={choice === value || (!choice && value === values[0])}
        title={title}
        line={line}
        onSelect={() => select(value)}
      >
        {value === "team" && !compact && (
          <span className="ob-choice__benefits">
            {benefits.map(([Glyph, text]) => (
              <span key={text}>
                <Glyph size={16} strokeWidth={1.75} aria-hidden="true" />
                {text}
              </span>
            ))}
          </span>
        )}
      </Choice>
    ));
  const title = invited
    ? "Where do you want to start?"
    : "How will you use Thencee?";
  return (
    <OnboardingShell
      dot={1}
      title={title}
      titleRef={heading}
      headline="A shared library for your whole team"
      visual={<SetupVisual />}
      frame="setup"
      footer={
        <OnboardingFooter
          onBack={() => {
            onboardingEvents.control("setup", "back");
            onBack();
          }}
          backDisabled={busy}
        >
          <OnboardingButton
            variant="primary"
            className="ob-setup__next"
            disabled={busy || !choice}
            onClick={() => void proceed()}
          >
            <span
              className={invite ? "ob-setup__name" : undefined}
              style={invite ? undefined : { width: 109 }}
            >
              {invite ? `Join ${invite.projectName}` : "Choose projects"}
            </span>
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      {invites && (
        <div
          ref={list}
          className="ob-setup"
          role="radiogroup"
          tabIndex={-1}
          aria-label={title}
          onKeyDown={(event) => {
            const move =
              event.key === "ArrowDown" || event.key === "ArrowRight"
                ? 1
                : event.key === "ArrowUp" || event.key === "ArrowLeft"
                  ? -1
                  : 0;
            if (!move) return;
            event.preventDefault();
            const focused = (event.target as HTMLElement).closest<HTMLElement>(
              "[data-choice]",
            )?.dataset.choice;
            const at = values.indexOf(focused ?? choice);
            const next =
              values[
                at < 0
                  ? move > 0
                    ? 0
                    : values.length - 1
                  : (at + move + values.length) % values.length
              ];
            select(next);
            list.current
              ?.querySelector<HTMLElement>(`[data-choice="${next}"]`)
              ?.focus();
          }}
        >
          {invited ? (
            <>
              <div className="ob-setup__section ob-setup__section--invites">
                <p>You’re invited</p>
                <div className="ob-setup__cards">
                  {found.map((row) => (
                    <Choice
                      key={row.projectId}
                      value={row.projectId}
                      selected={choice === row.projectId}
                      focusable={
                        choice === row.projectId ||
                        (!choice && row.projectId === values[0])
                      }
                      title={row.projectName}
                      line={invitation(row)}
                      onSelect={() => select(row.projectId)}
                    />
                  ))}
                </div>
              </div>
              <div className="ob-setup__section">
                <p>Or start your own</p>
                <div className="ob-setup__cards">{options(true)}</div>
              </div>
            </>
          ) : (
            options(false)
          )}
        </div>
      )}
    </OnboardingShell>
  );
}
