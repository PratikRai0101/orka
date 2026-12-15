import { OnboardingWindow, onboardingArt } from "../ui/onboarding/shell.js";
import "./intro.css";

function Chip({ wide }: { wide: "short" | "mid" | "long" }) {
  return (
    <span className={`ob-card__chip ob-card__chip--${wide}`}>
      <i />
      <i />
    </span>
  );
}

function Card({ side }: { side?: "left" | "right" }) {
  return (
    <div className={`ob-card${side ? ` ob-card--${side}` : " ob-card--you"}`}>
      <span className="ob-card__avatar" />
      <div className="ob-card__name">
        <i />
        <i />
      </div>
      <hr />
      <div className="ob-card__group">
        <i className="ob-card__label" />
        <div>
          <Chip wide="mid" />
        </div>
      </div>
      <div className="ob-card__group">
        <i className="ob-card__label ob-card__label--long" />
        <div>
          <Chip wide="long" />
          <Chip wide="short" />
        </div>
      </div>
    </div>
  );
}

export function ProfileVisual() {
  return (
    <div className="ob-cards">
      <Card side="left" />
      <Card />
      <Card side="right" />
    </div>
  );
}

const library = [
  ["Webhook retries hid a race", "maya", "Maya", "2h ago"],
  ["Release checklist", "sam", "Sam", "Yesterday"],
  ["Auth refactor", "you", "You", "Dec 3"],
  ["Fix cancelled sync state", "maya", "Maya", "Dec 2"],
] as const;

function Float({ name }: { name: string }) {
  return (
    <picture className={`ob-float ob-float--${name}`}>
      <source
        media="(min-width: 1440px) and (min-height: 900px)"
        srcSet={onboardingArt(`setup-float-${name}-1440.png`)}
      />
      <img src={onboardingArt(`setup-float-${name}.png`)} alt="" />
    </picture>
  );
}

export function SetupVisual() {
  return (
    <>
      <Float name="maya-blurred" />
      <OnboardingWindow title="Library" className="ob-library">
        <div className="ob-library__body">
          <div className="ob-library__table">
            <div className="ob-library__row ob-library__row--head">
              <span>Name</span>
              <span>Shared by</span>
              <span>Updated</span>
            </div>
            {library.map(([name, avatar, person, updated]) => (
              <div className="ob-library__row" key={name}>
                <span>{name}</span>
                <span>
                  <img
                    src={onboardingArt(`library-${avatar}.png`)}
                    width={20}
                    height={20}
                    alt=""
                  />
                  {person}
                </span>
                <span>{updated}</span>
              </div>
            ))}
          </div>
        </div>
      </OnboardingWindow>
      <Float name="you" />
      <Float name="maya" />
      <Float name="sam-blurred" />
    </>
  );
}
