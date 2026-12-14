import {
  CircleCheckIcon,
  LoaderIcon,
  TriangleAlertIcon,
  WifiOffIcon,
} from "lucide-react";

export type SyncPillState = "syncing" | "synced" | "offline" | "attention";

const labels: Record<SyncPillState, string> = {
  syncing: "Syncing",
  synced: "Synced",
  offline: "Offline",
  attention: "Needs attention",
};

export function SyncPill({ state }: { state: SyncPillState | null }) {
  if (!state) return null;
  const props = { strokeWidth: 1.75, "aria-hidden": true } as const;
  return (
    <span className={`ob-pill ob-pill--${state}`} role="status">
      {state === "syncing" ? (
        <LoaderIcon {...props} className="ob-spin" />
      ) : state === "synced" ? (
        <CircleCheckIcon {...props} />
      ) : state === "offline" ? (
        <WifiOffIcon {...props} />
      ) : (
        <TriangleAlertIcon {...props} />
      )}
      <span className={state === "syncing" ? "ob-shimmer" : undefined}>
        {labels[state]}
      </span>
    </span>
  );
}
