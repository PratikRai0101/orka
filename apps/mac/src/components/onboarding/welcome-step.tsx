import { ArrowLeftIcon, RefreshCwIcon } from "lucide-react";
import { useEffect, useRef } from "react";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import { OnboardingButton, onboardingArt } from "../ui/onboarding/shell.js";
import "./welcome.css";

const art = (name: string) => onboardingArt(`welcome/${name}`);

function Mark({ name, size }: { name: string; size: number }) {
  return <img src={art(name)} width={size} height={size} alt="" />;
}

function Profile({ mark }: { mark: string }) {
  return (
    <div className="ob-welcome__profile">
      <div>
        <span className="ob-welcome__avatar">
          <Mark name="user-14.svg" size={14} />
        </span>
        <Mark name={mark} size={12} />
      </div>
      <i />
    </div>
  );
}

export function WelcomeStep({
  busy,
  onOpen,
  onBack,
}: {
  busy: boolean;
  onOpen: () => void;
  onBack: () => void;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  const step = useOnboardingStep("welcome");
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
  }, []);
  return (
    <main
      className="ob-welcome"
      data-onboarding-frame="welcome"
      data-tauri-drag-region
    >
      <div className="ob-welcome__panel" data-tauri-drag-region>
        <h1 className="ob-welcome__title" ref={heading} tabIndex={-1}>
          <span className="ob-welcome__to">Welcome to</span>
          <img
            className="ob-welcome__name"
            src={onboardingArt("wordmark.svg")}
            alt="Thencee"
          />
        </h1>
        <div className="ob-welcome__card">
          <section className="ob-welcome__section">
            <div className="ob-welcome__art" aria-hidden="true">
              <div className="ob-welcome__agents">
                <span>
                  <Mark name="claude-17.svg" size={17} />
                </span>
                <span>
                  <Mark name="openai-17.svg" size={17} />
                </span>
                <span>
                  <Mark name="cursor-16.svg" size={16} />
                </span>
              </div>
              <div className="ob-welcome__context">
                <i />
                <i />
              </div>
            </div>
            <div className="ob-welcome__copy">
              <h2>Switch agents, keep your library</h2>
              <p>Available in every agent you connect.</p>
            </div>
          </section>
          <section className="ob-welcome__section">
            <div className="ob-welcome__art" aria-hidden="true">
              <div className="ob-welcome__knowledge">
                <div>
                  <b />
                  <i />
                  <RefreshCwIcon size={12} strokeWidth={1.75} />
                </div>
                <div>
                  <b />
                  <i />
                </div>
                <div>
                  <b />
                  <i />
                </div>
              </div>
            </div>
            <div className="ob-welcome__copy">
              <h2>Always up to date</h2>
              <p>Syncs as your team shares.</p>
            </div>
          </section>
          <section className="ob-welcome__section">
            <div className="ob-welcome__art" aria-hidden="true">
              <Profile mark="claude-12.svg" />
              <Profile mark="openai-12.svg" />
            </div>
            <div className="ob-welcome__copy">
              <h2>Stay aligned with your team</h2>
              <p>See what your teammates share.</p>
            </div>
          </section>
        </div>
        <div className="ob-welcome__footer">
          <button
            type="button"
            className="ob-welcome__back"
            aria-label="Back"
            disabled={busy}
            onClick={() => {
              onboardingEvents.control("welcome", "back");
              onBack();
            }}
          >
            <ArrowLeftIcon size={16} strokeWidth={1.75} aria-hidden="true" />
          </button>
          <OnboardingButton
            variant="primary"
            disabled={busy}
            onClick={() => {
              onboardingEvents.control("welcome", "open_home");
              step.completed();
              onOpen();
            }}
          >
            Open Thencee
          </OnboardingButton>
        </div>
      </div>
    </main>
  );
}
