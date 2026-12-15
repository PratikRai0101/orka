import { ArrowLeftIcon } from "lucide-react";
import React from "react";
import { Button, type ButtonProps } from "../button.js";
import { Modal } from "../modal.js";
import type { IconGlyph } from "../icons.js";
import { OnboardingToastSlot } from "./toast.js";
import "./shell.css";

export const onboardingArt = (name: string) =>
  `${import.meta.env.BASE_URL}onboarding-2/${name}`;

export type OnboardingDot = 0 | 1 | 2 | 3;

export function OnboardingWordmark() {
  return (
    <img
      className="ob-shell__wordmark"
      src={onboardingArt("wordmark.svg")}
      width={87}
      height={20}
      alt="Thencee"
    />
  );
}

export function OnboardingDots({ current }: { current: OnboardingDot }) {
  return (
    <ol className="ob-dots" aria-label="Setup progress">
      {[0, 1, 2, 3].map((index) => (
        <li
          key={index}
          aria-current={index === current ? "step" : undefined}
          aria-label={`Part ${index + 1} of 4`}
        />
      ))}
    </ol>
  );
}

export interface OnboardingShellProps {
  dot?: OnboardingDot;
  status?: React.ReactNode;
  visual?: React.ReactNode;
  headline?: string;
  centred?: boolean;
  title?: string;
  titleRef?: React.Ref<HTMLHeadingElement>;
  footer?: React.ReactNode;
  floatingToast?: boolean;
  frame?: string;
  children: React.ReactNode;
}

export function OnboardingShell({
  dot,
  status,
  visual,
  headline,
  centred,
  title,
  titleRef,
  footer,
  floatingToast,
  frame,
  children,
}: OnboardingShellProps) {
  const split = visual !== undefined || headline !== undefined;
  return (
    <main
      className={`ob-shell${split ? "" : " ob-shell--full"}`}
      data-onboarding-frame={frame}
      data-tauri-drag-region
    >
      <div className="ob-shell__left" data-tauri-drag-region>
        <header className="ob-shell__header" data-tauri-drag-region>
          <OnboardingWordmark />
          {(status || dot !== undefined) && (
            <div className="ob-shell__status">
              {status}
              {dot !== undefined && <OnboardingDots current={dot} />}
            </div>
          )}
        </header>
        <div
          className={`ob-shell__content${centred ? " ob-shell__content--centred" : ""}${centred && footer ? " ob-shell__content--footed" : ""}`}
          data-tauri-drag-region
        >
          {title && (
            <h1 className="ob-shell__title" ref={titleRef} tabIndex={-1}>
              {title}
            </h1>
          )}
          {children}
        </div>
        {floatingToast && <OnboardingToastSlot floating />}
        {footer}
      </div>
      {split && (
        <aside className="ob-shell__right" aria-hidden="true">
          <div className="ob-shell__panel">
            {headline && <p className="ob-shell__headline">{headline}</p>}
            <div className="ob-shell__visual">{visual}</div>
          </div>
        </aside>
      )}
    </main>
  );
}

export const OnboardingButton = React.forwardRef<
  HTMLButtonElement,
  ButtonProps & { wide?: boolean }
>(function OnboardingButton({ className = "", wide, ...props }, ref) {
  return (
    <Button
      {...props}
      ref={ref}
      className={`ob-button${wide ? " ob-button--wide" : ""} ${className}`.trim()}
    />
  );
});

export function OnboardingFooter({
  onBack,
  backDisabled,
  note,
  children,
}: {
  onBack?: () => void;
  backDisabled?: boolean;
  note?: string;
  children?: React.ReactNode;
}) {
  return (
    <footer className="ob-shell__footer">
      {onBack && (
        <button
          type="button"
          className="ob-back"
          aria-label="Back"
          disabled={backDisabled}
          onClick={onBack}
        >
          <ArrowLeftIcon size={16} strokeWidth={1.75} aria-hidden="true" />
        </button>
      )}
      <OnboardingToastSlot />
      {note ? (
        <p className="ob-shell__footer-note" role="status">
          {note}
        </p>
      ) : (
        <span className="ob-shell__footer-spacer" />
      )}
      {children}
    </footer>
  );
}

export function OnboardingTile({
  icon: Glyph,
  size = 22,
}: {
  icon: IconGlyph;
  size?: number;
}) {
  return (
    <span className="ob-tile" aria-hidden="true">
      <Glyph size={size} strokeWidth={1.75} />
    </span>
  );
}

export const OnboardingGhost = React.forwardRef<
  HTMLButtonElement,
  React.ButtonHTMLAttributes<HTMLButtonElement> & {
    small?: boolean;
    strong?: boolean;
  }
>(function OnboardingGhost({ small, strong, className = "", ...props }, ref) {
  return (
    <button
      type="button"
      {...props}
      ref={ref}
      className={`ob-ghost${small ? " ob-ghost--small" : ""}${strong ? " ob-ghost--strong" : ""} ${className}`.trim()}
    />
  );
});

export function OnboardingCentred({
  mark,
  title,
  titleRef,
  lines,
  centreActions,
  children,
}: {
  centreActions?: boolean;
  mark?: React.ReactNode;
  title: string;
  titleRef?: React.Ref<HTMLHeadingElement>;
  lines?: React.ReactNode;
  children?: React.ReactNode;
}) {
  return (
    <div className="ob-centred">
      <div className="ob-centred__heading">
        {mark ?? <OnboardingMark />}
        <div className="ob-centred__text">
          <h1 className="ob-centred__title" ref={titleRef} tabIndex={-1}>
            {title}
          </h1>
          {lines}
        </div>
      </div>
      {children && (
        <div
          className={`ob-centred__actions${centreActions ? " ob-centred__actions--centre" : ""}`}
        >
          {children}
        </div>
      )}
    </div>
  );
}

export function OnboardingMark() {
  return (
    <span className="ob-centred__mark" aria-hidden="true">
      <img src={onboardingArt("app-mark.svg")} width={64} height={64} alt="" />
    </span>
  );
}

export function OnboardingStepModal({
  icon: Glyph,
  title,
  body,
  onClose,
  busy,
  className = "",
  fields,
  children,
}: {
  icon: IconGlyph;
  title: string;
  body?: React.ReactNode;
  onClose: () => void;
  busy?: boolean;
  className?: string;
  fields?: React.ReactNode;
  children: React.ReactNode;
}) {
  return (
    <Modal
      legacyFrame
      title={title}
      onClose={onClose}
      className={`ob-modal ${className}`.trim()}
      backdropClassName="ob-scrim"
      onEscapeKeyDown={(event) => {
        if (busy) event.preventDefault();
      }}
    >
      <div className="ob-modal__head">
        <span className="ob-modal__tile" aria-hidden="true">
          <Glyph strokeWidth={1.75} />
        </span>
        <div className="ob-modal__text">
          <h2 className="ob-modal__title">{title}</h2>
          {body && <p className="ob-modal__body">{body}</p>}
        </div>
      </div>
      {fields}
      <div className="ob-modal__buttons">{children}</div>
    </Modal>
  );
}

export function OnboardingWindow({
  title,
  className = "",
  children,
}: {
  title: string;
  className?: string;
  children: React.ReactNode;
}) {
  return (
    <div className={`ob-window ${className}`.trim()}>
      <div className="ob-window__bar">
        <i />
        <i />
        <i />
        <span>{title}</span>
      </div>
      {children}
    </div>
  );
}
