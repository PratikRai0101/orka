import { onboardingArt } from "../ui/onboarding/shell.js";
import type { CSSProperties } from "react";
import "./sign-in.css";

const fit = (narrow: number, wide: number) =>
  ({ "--narrow": narrow, "--wide": wide }) as CSSProperties;

function Mark({ small }: { small?: boolean }) {
  return (
    <span className={`signin-visual__mark${small ? " is-small" : ""}`}>
      <img src={onboardingArt("thencee-chip.png")} alt="" />
      <img src={onboardingArt("thencee-glyph.svg")} alt="" />
    </span>
  );
}

function Source({
  avatar,
  label,
  width,
}: {
  avatar: string;
  label: string;
  width: CSSProperties;
}) {
  return (
    <span className="signin-visual__pill">
      <img src={onboardingArt(avatar)} width={18} height={18} alt="" />
      <span className="signin-visual__fit" style={width}>
        {label}
      </span>
    </span>
  );
}

export function SignInVisual() {
  return (
    <div className="signin-visual">
      <div className="signin-visual__bar">
        <i />
        <i />
        <i />
        <span>New session</span>
      </div>
      <div className="signin-visual__messages">
        <div className="signin-visual__row">
          <p className="signin-visual__bubble signin-visual__bubble--prompt">
            <Mark small />
            <b className="signin-visual__fit" style={fit(41, 58)}>
              Thencee
            </b>
            <span className="signin-visual__fit" style={fit(159, 226)}>
              has anyone already tried fixing the
            </span>
            <span>flaky checkout test?</span>
          </p>
        </div>
        <div className="signin-visual__answer">
          <p>
            Maya tried retries on Tuesday. They hid a race on the cart row, so
            she reverted.{"\n\n"}Sam already wrote a row-lock helper in cart.ts.
            Want me to use it?
          </p>
          <div className="signin-visual__sources">
            <span className="signin-visual__pill">
              <img
                src={onboardingArt("thencee-pill.svg")}
                width={18}
                height={18}
                alt=""
              />
              <strong className="signin-visual__fit" style={fit(36, 51)}>
                Thencee
              </strong>
              <em className="signin-visual__fit" style={fit(35, 49)}>
                3 results
              </em>
            </span>
            <Source
              avatar="avatar-maya.png"
              label="Maya’s session"
              width={fit(61, 88)}
            />
            <Source
              avatar="avatar-sam.png"
              label="Sam’s memory"
              width={fit(60, 85)}
            />
          </div>
        </div>
        <div className="signin-visual__row">
          <p className="signin-visual__bubble">Yes</p>
        </div>
        <div className="signin-visual__working">
          <Mark />
          <span>Calling Thencee · fetch_resource · Sam’s memory</span>
        </div>
      </div>
    </div>
  );
}
