import {
  BookMarkedIcon,
  ChevronDownIcon,
  CopyIcon,
  LoaderIcon,
  MessagesSquareIcon,
  TriangleAlertIcon,
  ZapIcon,
} from "lucide-react";
import { useEffect, useRef, useState } from "react";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
  OnboardingWindow,
  onboardingArt,
} from "../ui/onboarding/shell.js";
import { promptSets, promptText, type PromptSet } from "./model.js";
import type { PromptState } from "./use-agents.js";
import "./agents.css";

export const COPIED_MS = 2000;
const icons = [BookMarkedIcon, ZapIcon, MessagesSquareIcon];
const places = ["first", "second", "third"] as const;
const icon = { strokeWidth: 1.75, "aria-hidden": true } as const;

export function PromptVisual() {
  return (
    <OnboardingWindow title="Agent window" className="ob-agents-visual">
      <div className="ob-chat">
        <div className="ob-chat__greeting">
          <span>
            <img src={onboardingArt("agents/outline-claude-chat.svg")} alt="" />
          </span>
          <i />
          <i />
        </div>
        <div className="ob-chat__composer">
          <p>
            <i />
            <span>
              <i />
              <b />
            </span>
          </p>
          <div>
            <span>
              <i />
              <ChevronDownIcon {...icon} />
            </span>
            <img
              src={onboardingArt("agents/send.svg")}
              width={32}
              height={32}
              alt=""
            />
          </div>
        </div>
      </div>
    </OnboardingWindow>
  );
}

function Status({ state, set }: { state: PromptState; set: PromptSet }) {
  if (state === "worked")
    return (
      <span className="ob-state ob-state--synced" role="status">
        <img
          src={onboardingArt("check-12.svg")}
          width={12}
          height={12}
          alt=""
        />
        {set === "c" ? "Saved to your library" : "Agent connected"}
      </span>
    );
  if (state === "quiet")
    return (
      <span className="ob-state ob-state--offline" role="status">
        No call yet
      </span>
    );
  if (state === "expired")
    return (
      <span className="ob-state ob-state--attention" role="status">
        <TriangleAlertIcon {...icon} />
        Agent sign-in expired
      </span>
    );
  return (
    <span className="ob-state ob-state--syncing" role="status">
      <LoaderIcon {...icon} className="ob-spin" />
      Waiting for your agent
    </span>
  );
}

export function PromptStep({
  set,
  state,
  last,
  projectName,
  onCopy,
  onContinue,
  onLater,
  onBack,
}: {
  set: PromptSet;
  state: PromptState;
  last: boolean;
  projectName?: string;
  onCopy?: () => void;
  onContinue: () => void;
  onLater: () => void;
  onBack: () => void;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  const [copied, setCopied] = useState<number | null>(null);
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const step = useOnboardingStep("prompt");
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
    return () => clearTimeout(timer.current);
  }, []);
  const copy = (text: string, index: number) => {
    onboardingEvents.control("prompt", "prompt_copy", places[index]);
    onCopy?.();
    void navigator.clipboard.writeText(promptText(text, projectName)).then(
      () => {
        clearTimeout(timer.current);
        setCopied(index);
        timer.current = setTimeout(() => setCopied(null), COPIED_MS);
      },
      () => {},
    );
  };
  return (
    <OnboardingShell
      dot={3}
      title="Want to see it work?"
      titleRef={heading}
      headline={"See your library\nanswer a real prompt"}
      visual={<PromptVisual />}
      footer={
        <OnboardingFooter
          onBack={() => {
            onboardingEvents.control("prompt", "back");
            onBack();
          }}
        >
          {state === "quiet" && (
            <button
              type="button"
              className="ob-skip"
              onClick={() => {
                onboardingEvents.control("prompt", "later");
                step.skipped();
                onLater();
              }}
            >
              Do this later
            </button>
          )}
          <OnboardingButton
            variant="primary"
            onClick={() => {
              onboardingEvents.control("prompt", "continue");
              step.completed();
              onContinue();
            }}
          >
            {last ? "Finish setup" : "Invite team"}
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      <section
        className="ob-agents ob-prompts"
        aria-labelledby="ob-prompts-heading"
      >
        <header>
          <h2 id="ob-prompts-heading">Run any of these in your agent</h2>
          <Status state={state} set={set} />
        </header>
        <ul className="ob-prompts__list">
          {promptSets[set].map((text, index) => {
            const Icon = icons[index];
            return (
              <li key={text}>
                <span className="ob-prompts__text">
                  <span className="ob-agents__logo">
                    <Icon {...icon} />
                  </span>
                  <span>{text}</span>
                </span>
                <span
                  className="ob-prompts__copy"
                  data-copied={copied === index || undefined}
                >
                  <button
                    type="button"
                    className="ob-agents__button"
                    aria-label={`Copy prompt ${index + 1}`}
                    onClick={() => copy(text, index)}
                  >
                    <CopyIcon {...icon} />
                    Copy
                  </button>
                  {copied === index && (
                    <span className="ob-agents__done" role="status">
                      <img
                        src={onboardingArt("check-14.svg")}
                        width={14}
                        height={14}
                        alt=""
                      />
                      Copied
                    </span>
                  )}
                </span>
              </li>
            );
          })}
        </ul>
      </section>
    </OnboardingShell>
  );
}
