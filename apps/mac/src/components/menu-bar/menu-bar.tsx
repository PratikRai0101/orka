import { ArrowUpRightIcon, RefreshCwIcon } from "lucide-react";
import { useEffect, useLayoutEffect, useRef, useState } from "react";
import type { NativeCommand } from "../platform/native-command.js";
import { invoke } from "../platform/product-command.js";
import { motion, useReducedMotion } from "motion/react";
import type { Snapshot, SyncProgress } from "../../types.js";
import { Button } from "../ui/button.js";
import { Icon } from "../ui/icon.js";
import { spring } from "../../lib/springs.js";
import { useWebViewMenuPolicy } from "../../hooks/use-web-view-menu-policy.js";
import "./menu-bar.css";

export interface MenuBarSnapshot {
  user: string | null;
  onboarding: boolean;
  running: boolean;
  sync: Snapshot["sync"];
  progress: SyncProgress | null;
  projectCount: number;
  pending: number;
  issues: number;
}

function lastSynced(value?: string) {
  if (!value) return "Ready for your first sync";
  const elapsed = Math.max(0, Date.now() - Date.parse(value));
  if (!Number.isFinite(elapsed)) return "Waiting for sync status";
  if (elapsed < 60_000) return "Last synced just now";
  const minutes = Math.floor(elapsed / 60_000);
  if (minutes < 60) return `Last synced ${minutes}m ago`;
  if (minutes < 1440) return `Last synced ${Math.floor(minutes / 60)}h ago`;
  return `Last synced ${Math.floor(minutes / 1440)}d ago`;
}

export function MenuBar({ systemTray = false }: { systemTray?: boolean }) {
  useWebViewMenuPolicy();
  const [state, setState] = useState<MenuBarSnapshot | null>(null);
  const [readError, setReadError] = useState("");
  const [actionError, setActionError] = useState("");
  const [busy, setBusy] = useState(false);
  const locked = useRef(false);
  const readGeneration = useRef(0);
  const [requested, setRequested] = useState(false);
  const requestTime = useRef(0);
  const root = useRef<HTMLElement>(null);
  const progressDetails = useRef<HTMLDivElement>(null);
  const [progressHeight, setProgressHeight] = useState(0);
  const reducedMotion = useReducedMotion();

  useLayoutEffect(() => {
    const panel = root.current!;
    const details = progressDetails.current!;
    let frame = 0;
    let previousHeight = 0;
    let stopped = false;
    const observer = new ResizeObserver(() => {
      setProgressHeight(details.getBoundingClientRect().height);
      window.cancelAnimationFrame(frame);
      frame = window.requestAnimationFrame(() => {
        const height = Math.ceil(panel.getBoundingClientRect().height);
        if (height === previousHeight) return;
        previousHeight = height;
        void invoke("menu_bar_resize", { height }).catch((error) => {
          if (!stopped) setActionError(String(error));
        });
      });
    });
    observer.observe(panel);
    observer.observe(details);
    return () => {
      stopped = true;
      observer.disconnect();
      window.cancelAnimationFrame(frame);
    };
  }, []);

  useEffect(() => {
    let stopped = false;
    let timer: number;
    const poll = async () => {
      const generation = readGeneration.current;
      try {
        if (locked.current) return;
        const next = await invoke<MenuBarSnapshot>("menu_bar_snapshot");
        if (stopped || generation !== readGeneration.current) return;
        setState(next);
        setReadError("");
        setRequested(
          (current) =>
            current &&
            !next.progress &&
            (!next.sync?.lastSync ||
              Date.parse(next.sync.lastSync) < requestTime.current) &&
            Date.now() - requestTime.current < 15_000,
        );
      } catch (error) {
        if (!stopped && generation === readGeneration.current)
          setReadError(String(error));
      } finally {
        if (!stopped) timer = window.setTimeout(() => void poll(), 1000);
      }
    };
    void poll();
    const focus = () => root.current?.focus();
    window.addEventListener("focus", focus);
    focus();
    return () => {
      stopped = true;
      window.clearTimeout(timer);
      window.removeEventListener("focus", focus);
    };
  }, []);

  async function act(command: NativeCommand, args?: Record<string, unknown>) {
    if (locked.current) return;
    locked.current = true;
    readGeneration.current += 1;
    setBusy(true);
    setActionError("");
    try {
      await (command === "sync_now"
        ? invoke("menu_bar_action", { action: "sync" })
        : invoke(command, args));
      if (command === "sync_now") {
        requestTime.current = Date.now();
        setRequested(true);
      }
      setState(await invoke<MenuBarSnapshot>("menu_bar_snapshot"));
      setReadError("");
    } catch (error) {
      setActionError(String(error));
    } finally {
      locked.current = false;
      setBusy(false);
    }
  }

  const open = () => void act("menu_bar_action", { action: "open" });
  const signedIn = Boolean(state?.user) && !state?.onboarding;
  const openInStatus = Boolean(state) && !signedIn;
  const progress = signedIn && state?.running ? state.progress : null;
  const syncing = Boolean(progress) || (signedIn && requested);
  const offlineMessage = systemTray
    ? "Offline. Changes stay on this device."
    : "Offline. Changes stay on this Mac.";
  const detail = !state
    ? "Checking sync status…"
    : !signedIn
      ? state.onboarding
        ? "Open Thencee to finish setup."
        : "Open Thencee to sign in."
      : (progress?.label ??
        (requested
          ? "Waiting for sync to start…"
          : !state.running
            ? "Sync stopped. Open Thencee to check."
            : state.sync?.online === false
              ? offlineMessage
              : state.issues || state.sync?.error
                ? "Open Thencee to review sync issues."
                : lastSynced(state.sync?.lastSync)));
  const total = progress?.total;
  const completed =
    total && total > 0 && progress?.completed !== undefined
      ? Math.min(total, Math.max(0, progress.completed))
      : null;

  return (
    <main
      ref={root}
      tabIndex={-1}
      className="menu-bar-panel"
      aria-label={systemTray ? "Thencee system tray" : "Thencee menu bar"}
      onKeyDown={(event) => {
        if (event.key === "Escape") {
          event.preventDefault();
          void act("menu_bar_action", { action: "close" });
        }
      }}
    >
      <header className="menu-bar-heading">
        <h1>
          <picture>
            <source
              media="(prefers-color-scheme: light)"
              srcSet="/brand/thencee-lockup-ink@2x.png"
            />
            <img
              src="/brand/thencee-lockup-cream@2x.png"
              width={85}
              height={18}
              alt="Thencee"
            />
          </picture>
        </h1>
      </header>
      <section className="menu-bar-status" aria-label="Sync overview">
        <Button
          variant="primary"
          className="menu-bar-sync"
          disabled={
            busy ||
            (!openInStatus &&
              (!state?.running || Boolean(readError) || syncing))
          }
          onClick={openInStatus ? open : () => void act("sync_now")}
        >
          <Icon
            icon={openInStatus ? ArrowUpRightIcon : RefreshCwIcon}
            className={syncing ? "menu-bar-spinning" : ""}
          />
          {openInStatus ? "Open Thencee" : syncing ? "Syncing…" : "Sync now"}
        </Button>
        <div className="menu-bar-progress">
          <div className="menu-bar-progress-label">
            <p role="status">{detail}</p>
            {completed !== null && total && (
              <span>
                {completed} of {total}
              </span>
            )}
          </div>
          <motion.div
            className="menu-bar-progress-extra"
            initial={false}
            animate={{ height: progressHeight }}
            transition={reducedMotion ? { duration: 0 } : spring.moderate}
          >
            <div ref={progressDetails}>
              {progress?.detail && (
                <p className="menu-bar-detail">{progress.detail}</p>
              )}
              {completed !== null && total && (
                <progress
                  aria-label={progress?.label}
                  max={total}
                  value={completed}
                  aria-valuetext={`${completed} of ${total} complete`}
                />
              )}
            </div>
          </motion.div>
        </div>
      </section>
      {signedIn && (
        <dl className="menu-bar-counts" aria-label="Workspace overview">
          <div>
            <dt>Projects</dt>
            <dd>{state?.projectCount ?? 0}</dd>
          </div>
          <div>
            <dt>Queued changes</dt>
            <dd>{state?.pending ?? 0}</dd>
          </div>
          <div>
            <dt>Sync issues</dt>
            <dd>{state?.issues ?? 0}</dd>
          </div>
        </dl>
      )}
      {(actionError || readError) && (
        <p className="menu-bar-error" role="alert" tabIndex={0}>
          {actionError || readError}
        </p>
      )}
      <footer className="menu-bar-footer">
        {!openInStatus && (
          <Button variant="tertiary" size="sm" onClick={open} disabled={busy}>
            Open Thencee <Icon icon={ArrowUpRightIcon} size="sm" />
          </Button>
        )}
        <Button
          variant="tertiary"
          size="sm"
          onClick={() => void act("menu_bar_action", { action: "quit" })}
          disabled={busy}
        >
          Quit Thencee
        </Button>
      </footer>
    </main>
  );
}
