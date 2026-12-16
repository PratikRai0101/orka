import { useCallback, useEffect, useRef, useState } from "react";
import { invoke } from "../platform/product-command.js";
import { useOnboardingToast } from "../ui/onboarding/toast.js";
import {
  agentRows,
  type AgentId,
  type AgentRow,
  type AgentState,
} from "./agents-step.js";
import type { AgentActivity } from "./model.js";
import { setupPrompt } from "./setup-prompts.js";
import { onboardingCommand } from "./use-onboarding.js";

type PluginHost = "claude" | "codex";
type HostedKind = "claude" | "codex";
interface HostStatus {
  host: string;
  status: string;
}
export interface AgentStatus {
  hosted?: {
    offered?: string[];
    address?: string | null;
    connected?: string[];
    expired?: string[];
  };
  activity?: AgentActivity;
}
type Scope = { user: string | null; service?: string };

const hosts: Partial<Record<AgentId, PluginHost>> = {
  claude_local: "claude",
  codex_local: "codex",
};
const hosted: Partial<Record<AgentId, { kind: HostedKind; page: string }>> = {
  claude_hosted: {
    kind: "claude",
    page: "https://claude.ai/customize/connectors",
  },
  codex_hosted: {
    kind: "codex",
    page: "https://chatgpt.com/#settings/Connectors",
  },
};
const installed = new Set([
  "installed",
  "up_to_date",
  "updated",
  "update_available",
  "newer_package",
]);
export const AGENT_POLL_MS = 3000;
export const BROWSER_RETURN_MS = 8000;
export const BROWSER_LIMIT_MS = 10 * 60_000;

export const agentStatus = (
  scope: Scope,
  kind?: keyof AgentActivity,
  projectId?: string,
) => onboardingCommand<AgentStatus>("agents", { kind, projectId }, scope);

export const beginAgentSetup = (
  scope: Scope,
  kind: keyof AgentActivity,
  projectId?: string,
) => onboardingCommand("begin-agent-setup", { kind, projectId }, scope);

export async function localAgents(): Promise<AgentId[]> {
  const updates = await invoke<{ hosts: HostStatus[] }>(
    "plugin_update_status",
  ).catch(() => null);
  return (Object.entries(hosts) as [AgentId, PluginHost][])
    .filter(([, host]) =>
      updates?.hosts?.some(
        (found) => found.host === host && installed.has(found.status),
      ),
    )
    .map(([id]) => id);
}

export function useAgents(scope: Scope) {
  const toast = useOnboardingToast();
  const [states, setStates] = useState<Partial<Record<AgentId, AgentState>>>(
    {},
  );
  const [busy, setBusy] = useState<Partial<Record<AgentId, boolean>>>({});
  const live = useRef(true);
  const context = useRef(scope);
  const address = useRef<string | null>(null);
  const watches = useRef(new Map<AgentId, () => void>());
  const set = useCallback((id: AgentId, state: AgentState) => {
    if (live.current) setStates((known) => ({ ...known, [id]: state }));
  }, []);
  useEffect(() => {
    live.current = true;
    const watching = watches.current;
    void localAgents().then((found) => {
      for (const id of found) set(id, "connected");
    });
    void agentStatus(context.current).then(
      (status) => {
        address.current = status?.hosted?.address ?? null;
        for (const row of agentRows) {
          const remote = hosted[row.id];
          if (remote)
            set(
              row.id,
              status?.hosted?.connected?.includes(remote.kind)
                ? "connected"
                : address.current &&
                    status?.hosted?.offered?.includes(remote.kind)
                  ? "idle"
                  : "unavailable",
            );
          else if (!row.tag && !address.current) set(row.id, "unavailable");
        }
      },
      () => {
        for (const row of agentRows)
          if (!hosts[row.id]) set(row.id, "unavailable");
      },
    );
    return () => {
      live.current = false;
      for (const stop of watching.values()) stop();
      watching.clear();
    };
  }, [set]);
  const failed = (row: AgentRow) => {
    set(row.id, "failed");
    toast.show({
      kind: "agent_connect",
      message: `Couldn’t connect ${row.name}.`,
    });
  };
  const watch = (row: AgentRow, kind: HostedKind) => {
    const started = Date.now();
    let returned = 0;
    const back = () => {
      returned ||= Date.now();
    };
    const stop = () => {
      clearInterval(timer);
      window.removeEventListener("focus", back);
      watches.current.delete(row.id);
    };
    const timer = setInterval(() => {
      void agentStatus(context.current).then(
        (status) => {
          if (!watches.current.has(row.id)) return;
          const done = status?.hosted?.connected?.includes(kind);
          const over =
            (returned && Date.now() - returned > BROWSER_RETURN_MS) ||
            Date.now() - started > BROWSER_LIMIT_MS;
          if (!done && !over) return;
          stop();
          set(row.id, done ? "connected" : "idle");
        },
        () => {},
      );
    }, AGENT_POLL_MS);
    window.addEventListener("focus", back);
    watches.current.set(row.id, stop);
  };
  const connect = (row: AgentRow) => {
    const host = hosts[row.id];
    const remote = hosted[row.id];
    if (busy[row.id] || watches.current.has(row.id)) return;
    if (remote) {
      const url = address.current;
      if (!url) return failed(row);
      set(row.id, "waiting");
      void navigator.clipboard
        .writeText(url)
        .then(
          () => true,
          () => false,
        )
        .then(async (copied) => {
          await invoke("open_web_link", { url: remote.page });
          return copied;
        })
        .then(
          (copied) => {
            if (!live.current) return;
            watch(row, remote.kind);
            if (copied)
              toast.show({
                kind: "other",
                tone: "neutral",
                message: "Server address copied.",
              });
          },
          () => {
            if (live.current) failed(row);
          },
        );
      return;
    }
    if (!host) return;
    setBusy((known) => ({ ...known, [row.id]: true }));
    void invoke<HostStatus>("install_orka_plugin", { host })
      .then(
        (result) => installed.has(result?.status),
        () => false,
      )
      .then((connected) => {
        if (!live.current) return;
        setBusy((known) => ({ ...known, [row.id]: false }));
        if (connected) set(row.id, "connected");
        else failed(row);
      });
  };
  const setUp = (row: AgentRow) => {
    const url = address.current;
    if (!url) return;
    void navigator.clipboard.writeText(setupPrompt(row.id, row.name, url)).then(
      () => set(row.id, "copied"),
      () => {
        if (live.current)
          toast.show({
            kind: "other",
            message: "Couldn’t copy the setup prompt.",
          });
      },
    );
  };
  return { states, busy, connect, setUp };
}

export type PromptState = "waiting" | "worked" | "quiet" | "expired";
export const NO_CALL_MS = 60_000;

export function useAgentActivity(
  scope: Scope,
  worked: (seen: AgentActivity) => boolean,
  kind: keyof AgentActivity,
  projectId?: string,
) {
  const [state, setState] = useState<PromptState>("waiting");
  const { user, service } = scope;
  const check = useRef(worked);
  useEffect(() => {
    check.current = worked;
  });
  useEffect(() => {
    let live = true;
    const context = { user, service };
    const started = Date.now();
    setState("waiting");
    const read = () =>
      void Promise.all([
        agentStatus(context, kind, projectId),
        localAgents(),
      ]).then(
        ([status, local]) => {
          if (!live) return;
          const seen = status?.activity;
          if (seen && check.current(seen)) {
            clearInterval(timer);
            return setState("worked");
          }
          const remote = status?.hosted;
          setState(
            !local.length &&
              !remote?.connected?.length &&
              remote?.expired?.length
              ? "expired"
              : Date.now() - started >= NO_CALL_MS
                ? "quiet"
                : "waiting",
          );
        },
        () => {},
      );
    const timer = setInterval(read, AGENT_POLL_MS);
    void beginAgentSetup(context, kind, projectId)
      .finally(() => {
        if (live) read();
      })
      .catch(() => {});
    return () => {
      live = false;
      clearInterval(timer);
    };
  }, [user, service, kind, projectId]);
  return state;
}
