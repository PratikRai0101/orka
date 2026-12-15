import { PanelTopIcon, RefreshCwIcon, UsersIcon } from "lucide-react";
import React, { useEffect, useRef } from "react";
import { Modal } from "../ui/modal.js";
import { onboardingArt } from "../ui/onboarding/shell.js";

export type BackgroundModalState = "ask" | "turning" | "settings";

const projects = [
  ["Thencee Public", "Just now"],
  ["acme-web", "2m ago"],
  ["acme-api", "5m ago"],
  ["design-system", "9m ago"],
] as const;

function BackgroundVisual() {
  return (
    <div className="ob-background__visual" aria-hidden="true">
      <div className="ob-background__window">
        <div className="ob-background__bar">
          <img
            src={onboardingArt("home/menubar-glyph-10.svg")}
            width={10}
            height={10}
            alt=""
          />
          <span>Wed 9 Dec 2:43 PM</span>
        </div>
        <div className="ob-background__popover">
          <div className="ob-background__status">
            <span>
              <i />
              Auto-sync
            </span>
          </div>
          <ul>
            {projects.map(([name, time]) => (
              <li key={name}>
                <i />
                <span>{name}</span>
                <span>{time}</span>
              </li>
            ))}
          </ul>
        </div>
      </div>
    </div>
  );
}

export function BackgroundSyncModal({
  state,
  solo,
  toast,
  onTurnOn,
  onOpenSettings,
  onNotNow,
}: {
  state: BackgroundModalState;
  solo: boolean;
  toast?: React.ReactNode;
  onTurnOn: () => void;
  onOpenSettings: () => void;
  onNotNow: () => void;
}) {
  const settings = state === "settings";
  const turning = state === "turning";
  const primary = useRef<HTMLButtonElement>(null);
  const was = useRef(state);
  useEffect(() => {
    if (was.current === "turning" && state !== "turning")
      primary.current?.focus();
    was.current = state;
  }, [state]);
  const title = settings
    ? "Allow Thencee in System Settings"
    : solo
      ? "Always have the latest in every agent?"
      : "Always have the latest from your team?";
  const lines = settings
    ? [
        "Open Login Items & Extensions",
        "Turn on Thencee under Allow in the Background",
        "Return here and sync starts",
      ]
    : [
        "Syncs even when the window is closed",
        solo
          ? "Every agent gets your latest work"
          : "Shared updates sync without opening Thencee",
        "See status and pause from the menu bar",
      ];
  const glyphs = [RefreshCwIcon, UsersIcon, PanelTopIcon];
  return (
    <Modal
      legacyFrame
      title={title}
      onClose={() => {
        if (!turning) onNotNow();
      }}
      className="ob-background"
      backdropClassName="ob-background-scrim"
      onEscapeKeyDown={(event) => {
        if (turning) event.preventDefault();
      }}
    >
      <BackgroundVisual />
      <div className="ob-background__content">
        <div className="ob-background__text">
          <h2 className="ob-background__title">{title}</h2>
          <ul className="ob-background__lines">
            {lines.map((line, index) => {
              const Glyph = glyphs[index];
              return (
                <li key={line}>
                  <span aria-hidden="true">
                    <Glyph size={12} strokeWidth={1.75} />
                  </span>
                  {line}
                </li>
              );
            })}
          </ul>
        </div>
        <div className="ob-background__actions">
          <button
            type="button"
            className="ob-background__button"
            disabled={turning}
            onClick={onNotNow}
          >
            Not now
          </button>
          <button
            ref={primary}
            type="button"
            className="ob-background__button ob-background__button--primary"
            disabled={turning}
            onClick={settings ? onOpenSettings : onTurnOn}
          >
            {settings
              ? "Open System Settings"
              : turning
                ? "Turning on…"
                : "Turn on"}
          </button>
        </div>
      </div>
      {toast}
    </Modal>
  );
}
