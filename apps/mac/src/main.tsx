import "./lib/webkit-compat.js";
import { createRoot } from "react-dom/client";
import { MotionConfig } from "motion/react";
import { App } from "./app.js";
import { DevelopmentTools } from "./components/dev/development-tools.js";
import "@fontsource-variable/inter";
import "@fontsource/ibm-plex-mono/400.css";
import "@fontsource/ibm-plex-mono/500.css";
import "./style.css";
import { MenuBar } from "./components/menu-bar/menu-bar.js";
import { DesktopWindow } from "./components/ui/desktop-window.js";

const query = new URLSearchParams(window.location.search);
const menuBar = query.has("menu-bar");
const trayPlatform = menuBar ? query.get("system-tray") : null;
if (menuBar) document.documentElement.classList.add("menu-bar-window");
if (trayPlatform !== null)
  document.documentElement.dataset.systemTray = trayPlatform;

createRoot(document.getElementById("root")!).render(
  <MotionConfig reducedMotion="user">
    {menuBar ? (
      <MenuBar systemTray={trayPlatform !== null} />
    ) : (
      <DevelopmentTools>
        <DesktopWindow>
          <App />
        </DesktopWindow>
      </DevelopmentTools>
    )}
  </MotionConfig>,
);
