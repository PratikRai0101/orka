import { useSyncExternalStore } from "react";
import { Agentation } from "agentation";

function observeOverlays(changed: () => void) {
  const observer = new MutationObserver(() => {
    activeOverlay()
      ?.querySelector('[data-agentation-portal][aria-hidden="true"]')
      ?.removeAttribute("aria-hidden");
    changed();
  });
  observer.observe(document.body, {
    childList: true,
    subtree: true,
    attributes: true,
    attributeFilter: ["data-state"],
  });
  return () => observer.disconnect();
}

function activeOverlay() {
  const overlays = document.querySelectorAll<HTMLElement>(
    '.modal[data-state="open"], .drawer[data-state="open"]',
  );
  return overlays[overlays.length - 1] ?? null;
}

export default function AnnotationTools() {
  const portalContainer = useSyncExternalStore(observeOverlays, activeOverlay);
  return (
    <Agentation
      appName="Thencee"
      enableKeyboardShortcuts={false}
      portalContainer={portalContainer}
    />
  );
}
