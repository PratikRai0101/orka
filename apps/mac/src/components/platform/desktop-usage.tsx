import {
  createContext,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  type ReactNode,
} from "react";
import { invoke, isTauri } from "@tauri-apps/api/core";
import type { NativeCommand } from "./native-command.js";
import type { ProductEvent } from "./product-event.js";
import type { Snapshot } from "../../types.js";

export type DesktopScreen =
  | "screen:projects"
  | "screen:sessions"
  | "screen:memories"
  | "screen:skills"
  | "screen:plans"
  | "screen:reviews"
  | "screen:members"
  | "screen:logs"
  | "screen:settings";

type ProductSignal = ProductEvent | `${ProductEvent}:${string}`;
export type ProductScreen = DesktopScreen | ProductSignal;
type DesktopUsageEvent = DesktopScreen | ProductSignal;
type Scope = { accountId: string; serviceOrigin: string };

const screenDwellMs = 750;
const batchDelayMs = 1_250;
const batchLimit = 16;
const dailyScreenLimit = 45;
const dailyLimit = 180;
const utcDayMs = 86_400_000;
const dailyCounts = new Map<string, { total: number; screens: number }>();
let budgetDay = Math.floor(Date.now() / utcDayMs);

const isForeground = () => !document.hidden && document.hasFocus();

class DesktopUsage {
  private active = false;
  private inFlight = false;
  private pending: DesktopUsageEvent[] = [];
  private timer: number | undefined;
  private lastScreen: string | undefined;
  private readonly budgetKey: string;

  constructor(private readonly scope: Scope) {
    this.budgetKey = JSON.stringify([scope.serviceOrigin, scope.accountId]);
  }

  start() {
    this.active = true;
  }

  stop() {
    this.active = false;
    window.clearTimeout(this.timer);
    this.timer = undefined;
    this.lastScreen = undefined;
    this.pending = [];
  }

  screen(screen: ProductScreen, localKey = "") {
    const identity = JSON.stringify([screen, localKey]);
    if (identity !== this.lastScreen && this.enqueue(screen))
      this.lastScreen = identity;
  }

  feature(feature: ProductSignal) {
    return this.enqueue(feature);
  }

  private enqueue(event: DesktopUsageEvent) {
    if (!this.active || this.pending.length >= batchLimit) return false;

    const day = Math.floor(Date.now() / utcDayMs);
    if (day !== budgetDay) {
      budgetDay = day;
      dailyCounts.clear();
    }
    const count = dailyCounts.get(this.budgetKey) ?? { total: 0, screens: 0 };
    const screen =
      event.startsWith("screen:") || event.split(":", 1)[0].endsWith("_viewed");
    if (
      count.total >= dailyLimit ||
      (screen && count.screens >= dailyScreenLimit)
    )
      return false;
    count.total += 1;
    if (screen) count.screens += 1;
    dailyCounts.set(this.budgetKey, count);
    this.pending.push(event);
    this.schedule();
    return true;
  }

  private schedule() {
    if (
      !this.active ||
      this.inFlight ||
      this.timer !== undefined ||
      !this.pending.length
    )
      return;
    this.timer = window.setTimeout(() => {
      this.timer = undefined;
      const events = this.pending;
      this.pending = [];
      this.inFlight = true;
      void invoke("record_desktop_usage" satisfies NativeCommand, {
        ...this.scope,
        events,
      })
        .catch(() => {})
        .finally(() => {
          this.inFlight = false;
          this.schedule();
        });
    }, batchDelayMs);
  }
}

let foregroundUsage: DesktopUsage | undefined;
let signedIn = false;
const held: ProductSignal[] = [];

export function productActionOrHold() {
  const record = productAction();
  return (
    event: ProductEvent,
    ...dimensions: (string | number | boolean)[]
  ) => {
    if (signedIn || foregroundUsage) return record(event, ...dimensions);
    if (held.length < batchLimit)
      held.push(dimensions.length ? `${event}:${dimensions.join(":")}` : event);
    return false;
  };
}

function productRecorder(scope: DesktopUsage | undefined) {
  const usage = isForeground() ? scope : undefined;
  return (
    event: ProductEvent,
    ...dimensions: (string | number | boolean)[]
  ) => {
    const signal: ProductSignal = dimensions.length
      ? `${event}:${dimensions.join(":")}`
      : event;
    return usage?.feature(signal) ?? false;
  };
}

const UsageContext = createContext<DesktopUsage | undefined>(undefined);

export function productAction() {
  return productRecorder(foregroundUsage);
}

export function useProductAction() {
  const usage = useContext(UsageContext);
  return useCallback(() => productRecorder(usage), [usage]);
}

export function DesktopUsageProvider({
  state,
  children,
}: {
  state: Pick<Snapshot, "user" | "config">;
  children: ReactNode;
}) {
  const accountId = state.user;
  const serviceOrigin = state.config?.apiUrl;
  const selfHosted = state.config?.mode === "self-hosted";
  const usage = useMemo(
    () =>
      isTauri() && accountId && serviceOrigin && !selfHosted
        ? new DesktopUsage({ accountId, serviceOrigin })
        : undefined,
    [accountId, serviceOrigin, selfHosted],
  );
  useLayoutEffect(() => {
    usage?.start();
    foregroundUsage = usage;
    signedIn = Boolean(accountId);
    if (signedIn) for (const signal of held.splice(0)) usage?.feature(signal);
    return () => {
      usage?.stop();
      if (foregroundUsage === usage) foregroundUsage = undefined;
    };
  }, [usage, accountId]);
  return (
    <UsageContext.Provider value={usage}>{children}</UsageContext.Provider>
  );
}

export function useProductView(screen?: ProductScreen, localKey = "") {
  const usage = useContext(UsageContext);
  useLayoutEffect(() => {
    if (!usage || !screen) return;
    let dwell: number | undefined;
    let recorded = false;
    const update = () => {
      window.clearTimeout(dwell);
      if (recorded || !isForeground()) return;
      dwell = window.setTimeout(() => {
        if (isForeground()) {
          usage.screen(screen, localKey);
          recorded = true;
        }
      }, screenDwellMs);
    };
    window.addEventListener("focus", update);
    window.addEventListener("blur", update);
    document.addEventListener("visibilitychange", update);
    update();
    return () => {
      window.clearTimeout(dwell);
      window.removeEventListener("focus", update);
      window.removeEventListener("blur", update);
      document.removeEventListener("visibilitychange", update);
    };
  }, [screen, usage, localKey]);
}

export function DesktopUsageScreen({
  screen,
  localKey,
}: {
  screen?: ProductScreen;
  localKey?: string;
}) {
  useProductView(screen, localKey);
  return null;
}
