import { CheckIcon, CopyIcon, LinkIcon } from "lucide-react";
import { onboardingArt } from "../ui/onboarding/shell.js";

export type HomeStepId =
  "sharing" | "prompt" | "background" | "invite" | "github" | "skill" | "agent";
export type HomeStepState = "todo" | "locked" | "done";

export interface HomeStep {
  id: HomeStepId;
  title: string;
  state: HomeStepState;
  label: string;
  icon?: "copy" | "link" | "copied";
  onAction: () => void;
}

const icons = { copy: CopyIcon, link: LinkIcon, copied: CheckIcon };

function sector(fraction: number) {
  const turn = Math.min(Math.max(fraction, 0), 0.9999);
  const angle = turn * 2 * Math.PI;
  const point = (radius: number) => [
    10 + radius * Math.sin(angle),
    10 - radius * Math.cos(angle),
  ];
  const [outerX, outerY] = point(10);
  const [innerX, innerY] = point(7);
  const large = turn > 0.5 ? 1 : 0;
  return `M10 0A10 10 0 ${large} 1 ${outerX} ${outerY}L${innerX} ${innerY}A7 7 0 ${large} 0 10 3Z`;
}

export function ProgressRing({ done, total }: { done: number; total: number }) {
  return (
    <svg
      className="ob-ring"
      width={20}
      height={20}
      viewBox="0 0 20 20"
      aria-hidden="true"
    >
      <path
        className="ob-ring__track"
        d="M20 10A10 10 0 1 1 0 10A10 10 0 1 1 20 10ZM3 10A7 7 0 1 0 17 10A7 7 0 1 0 3 10Z"
        fillRule="evenodd"
      />
      {done > 0 && <path className="ob-ring__done" d={sector(done / total)} />}
    </svg>
  );
}

export function sortSteps(steps: HomeStep[]) {
  return [
    ...steps.filter((step) => step.state !== "done"),
    ...steps.filter((step) => step.state === "done"),
  ];
}

export function HomeChecklist({ steps }: { steps: HomeStep[] }) {
  const done = steps.filter((step) => step.state === "done").length;
  return (
    <section className="ob-home" aria-labelledby="ob-home-title">
      <div className="ob-home__header">
        <h2 id="ob-home-title">Finish setting up Thencee</h2>
        <span className="ob-home__progress">
          <ProgressRing done={done} total={steps.length} />
          <span>
            {done} of {steps.length}
          </span>
        </span>
      </div>
      <ol className="ob-home__steps">
        {sortSteps(steps).map((step) => {
          const Glyph = step.icon && icons[step.icon];
          return (
            <li
              key={step.id}
              className="ob-home__step"
              data-state={step.state}
              data-step={step.id}
            >
              {step.state === "done" ? (
                <img
                  className="ob-home__status"
                  src={onboardingArt("home/done-18.svg")}
                  width={18}
                  height={18}
                  alt="Done"
                />
              ) : (
                <span
                  className="ob-home__status"
                  role="img"
                  aria-label={step.state === "locked" ? "Locked" : "To do"}
                />
              )}
              <span className="ob-home__title" id={`ob-home-${step.id}`}>
                {step.title}
              </span>
              <button
                type="button"
                className="ob-home__action"
                aria-describedby={`ob-home-${step.id}`}
                disabled={step.state === "locked"}
                onClick={step.onAction}
              >
                {Glyph && (
                  <Glyph size={12} strokeWidth={1.75} aria-hidden="true" />
                )}
                {step.label}
              </button>
            </li>
          );
        })}
      </ol>
    </section>
  );
}
