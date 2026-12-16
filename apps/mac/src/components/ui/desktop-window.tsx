import React, {
  createContext,
  useContext,
  useEffect,
  useState,
  type ReactNode,
} from "react";
import { createPortal } from "react-dom";
import { isTauri } from "@tauri-apps/api/core";
import { getCurrentWindow, type Window } from "@tauri-apps/api/window";
import { CopyIcon, MinusIcon, SquareIcon, XIcon } from "lucide-react";
import { IconButton } from "./icon-button.js";

const ControlsAnchor = createContext<
  ((element: HTMLDivElement | null) => void) | undefined
>(undefined);

export function WindowControlsAnchor() {
  const attach = useContext(ControlsAnchor);
  return attach ? <div ref={attach} /> : null;
}

function reportWindowError(error: unknown) {
  console.error("Could not update the Thencee window", error);
}

export function DesktopWindow({ children }: { children: ReactNode }) {
  const [appWindow, setAppWindow] = useState<Window>();
  const [maximized, setMaximized] = useState(false);
  const [controlsAnchor, setControlsAnchor] = useState<HTMLDivElement | null>(
    null,
  );

  useEffect(() => {
    if (!isTauri()) return;
    let window: Window;
    try {
      window = getCurrentWindow();
    } catch {
      return;
    }
    let active = true;
    let unlisten: (() => void) | undefined;

    async function initialize() {
      const undecorated = Object.is(await window.isDecorated(), false);
      if (!undecorated || !active) return;
      setAppWindow(window);
      async function refreshMaximized() {
        const value = await window.isMaximized();
        if (active) setMaximized(value);
      }
      const unsubscribe = await window.onResized(() => {
        void refreshMaximized().catch(reportWindowError);
      });
      if (!active) {
        unsubscribe();
        return;
      }
      unlisten = unsubscribe;
      await refreshMaximized();
    }

    void initialize().catch(reportWindowError);
    return () => {
      active = false;
      unlisten?.();
    };
  }, []);

  const maximizeLabel = maximized ? "Restore window" : "Maximize window";
  const controls = appWindow && (
    <div
      className="desktop-window-buttons"
      role="group"
      aria-label="Window controls"
    >
      <IconButton
        icon={MinusIcon}
        size="sm"
        variant="tertiary"
        aria-label="Minimize window"
        onClick={() => void appWindow.minimize().catch(reportWindowError)}
      />
      <IconButton
        icon={maximized ? CopyIcon : SquareIcon}
        size="sm"
        variant="tertiary"
        aria-label={maximizeLabel}
        onClick={() => void appWindow.toggleMaximize().catch(reportWindowError)}
      />
      <IconButton
        icon={XIcon}
        size="sm"
        variant="tertiary"
        aria-label="Close window"
        onClick={() => void appWindow.close().catch(reportWindowError)}
      />
    </div>
  );

  return (
    <ControlsAnchor.Provider value={appWindow ? setControlsAnchor : undefined}>
      <div
        data-window-controls={
          appWindow ? (controlsAnchor ? "integrated" : "standalone") : undefined
        }
      >
        {controls &&
          (controlsAnchor ? (
            createPortal(controls, controlsAnchor)
          ) : (
            <div className="desktop-window-controls">
              <div
                className="desktop-window-drag-region"
                data-tauri-drag-region
              />
              {controls}
            </div>
          ))}
        {children}
      </div>
    </ControlsAnchor.Provider>
  );
}
