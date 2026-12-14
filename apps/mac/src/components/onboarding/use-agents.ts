import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "../platform/product-command.js";
import { useOnboardingToast } from "../ui/onboarding/toast.js";
import type { AgentId, AgentRow, AgentState } from "./agents-step.js";
import { onboardingCommand } from "./use-onboarding.js";

type PluginHost = "claude" | "codex";
interface HostStatus {
  host: string;
  status: string;
}
interface AgentStatus {
  hosted?: { available?: boolean; connected?: string[] };
}
const hosts: Partial<Record<AgentId, PluginHost>> = {
  claude_local: "claude",
  codex_local: "codex",
};
const hosted: AgentId[] = ["claude_hosted", "codex_hosted"];
const installed = new Set([
  "installed",
  "up_to_date",
  "updated",
  "update_available",
  "newer_package",
]);

export function useAgents(scope: { user: string | null; service?: string }) {
  const toast = useOnboardingToast();
  const [states, setStates] = useState<Partial<Record<AgentId, AgentState>>>(
    {},
  );
  const [busy, setBusy] = useState<Partial<Record<AgentId, boolean>>>({});
  const live = useRef(true);
  const context = useRef(scope);
  const set = useCallback((id: AgentId, state: AgentState) => {
    if (live.current) setStates((known) => ({ ...known, [id]: state }));
  }, []);
  useEffect(() => {
    live.current = true;
    void invoke<{ hosts: HostStatus[] }>("plugin_update_status").then(
      (updates) => {
        for (const [id, host] of Object.entries(hosts) as [
          AgentId,
          PluginHost,
        ][])
          if (
            updates?.hosts?.some(
              (found) => found.host === host && installed.has(found.status),
            )
          )
            set(id, "connected");
      },
      () => {},
    );
    void onboardingCommand<AgentStatus>("agents", {}, context.current).then(
      (status) => {
        for (const id of hosted)
          set(
            id,
            status?.hosted?.connected?.includes(id)
              ? "connected"
              : status?.hosted?.available
                ? "idle"
                : "unavailable",
          );
      },
      () => {
        for (const id of hosted) set(id, "unavailable");
      },
    );
    return () => {
      live.current = false;
    };
  }, [set]);
  const connect = (row: AgentRow) => {
    const host = hosts[row.id];
    if (!host || busy[row.id]) return;
    setBusy((known) => ({ ...known, [row.id]: true }));
    void invoke<HostStatus>("install_orka_plugin", { host })
      .then(
        (result) => installed.has(result?.status),
        () => false,
      )
      .then((connected) => {
        if (!live.current) return;
        setBusy((known) => ({ ...known, [row.id]: false }));
        set(row.id, connected ? "connected" : "failed");
        if (!connected)
          toast.show({
            kind: "agent_connect",
            message: `Couldn’t connect ${row.name}.`,
          });
      });
  };
  return { states, busy, connect };
}
