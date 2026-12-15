import { ArrowUpRightIcon, LoaderIcon } from "lucide-react";
import { useEffect, useRef } from "react";
import {
  onboardingEvents,
  useOnboardingStep,
} from "../platform/onboarding-events.js";
import type { OnboardingAgentId } from "../platform/onboarding-vocabulary.js";
import {
  OnboardingButton,
  OnboardingFooter,
  OnboardingShell,
  OnboardingWindow,
  onboardingArt,
} from "../ui/onboarding/shell.js";
import { SyncPill, type SyncPillState } from "../ui/onboarding/sync-pill.js";
import "./agents.css";

export type AgentId = Exclude<OnboardingAgentId, "other">;
export type AgentState =
  "idle" | "waiting" | "connected" | "failed" | "unavailable" | "copied";
export interface AgentRow {
  id: AgentId;
  name: string;
  logo: string;
  tag?: "Local" | "Hosted";
}
export const agentRows: AgentRow[] = [
  { id: "claude_local", name: "Claude Code", logo: "claude", tag: "Local" },
  { id: "codex_local", name: "Codex", logo: "openai", tag: "Local" },
  { id: "codex_hosted", name: "Codex", logo: "openai", tag: "Hosted" },
  {
    id: "claude_hosted",
    name: "Claude Code",
    logo: "claude-hosted",
    tag: "Hosted",
  },
  { id: "cursor", name: "Cursor", logo: "cursor" },
  { id: "copilot", name: "GitHub Copilot", logo: "github-copilot" },
  { id: "gemini", name: "Gemini CLI", logo: "gemini-cli" },
  { id: "windsurf", name: "Windsurf", logo: "windsurf" },
  { id: "cline", name: "Cline", logo: "cline" },
  { id: "opencode", name: "OpenCode", logo: "opencode" },
  { id: "zed", name: "Zed", logo: "zed" },
];
export const agentLabel = ({ name, tag }: AgentRow) =>
  tag ? `${name} (${tag.toLowerCase()})` : name;

const outlined = [
  "claude",
  "openai",
  "cursor",
  "github-copilot",
  "gemini-cli",
  "windsurf",
];

export function AgentsVisual() {
  return (
    <OnboardingWindow title="Agents" className="ob-agents-visual">
      <div className="ob-agents-visual__body">
        {outlined.map((logo) => (
          <div key={logo}>
            <span>
              <img src={onboardingArt(`agents/outline-${logo}.svg`)} alt="" />
            </span>
            <p>
              <i />
              <i />
            </p>
          </div>
        ))}
      </div>
    </OnboardingWindow>
  );
}

function Done({ children }: { children: string }) {
  return (
    <span className="ob-agents__done" role="status">
      <img src={onboardingArt("check-14.svg")} width={14} height={14} alt="" />
      {children}
    </span>
  );
}

function Control({
  row,
  state,
  busy,
  onConnect,
  onSetUp,
}: {
  row: AgentRow;
  state: AgentState;
  busy: boolean;
  onConnect: () => void;
  onSetUp: () => void;
}) {
  const label = agentLabel(row);
  if (state === "unavailable")
    return <span className="ob-agents__missing">Not on this server</span>;
  if (state === "connected") return <Done>Connected</Done>;
  if (state === "copied") return <Done>Prompt copied</Done>;
  if (state === "waiting")
    return (
      <span className="ob-state ob-state--syncing" role="status">
        <LoaderIcon strokeWidth={1.75} aria-hidden="true" className="ob-spin" />
        Waiting for browser
      </span>
    );
  if (!row.tag)
    return (
      <button
        type="button"
        className="ob-agents__button"
        aria-label={`Set up ${label}`}
        onClick={onSetUp}
      >
        Set up
        <ArrowUpRightIcon strokeWidth={1.75} aria-hidden="true" />
      </button>
    );
  return (
    <button
      type="button"
      className="ob-agents__button"
      aria-label={`${state === "failed" ? "Retry" : "Connect"} ${label}`}
      aria-busy={busy || undefined}
      disabled={busy}
      onClick={onConnect}
    >
      {state === "failed" ? "Retry" : "Connect"}
    </button>
  );
}

export function AgentsStep({
  states,
  busy,
  sync,
  backDisabled,
  onConnect,
  onSetUp,
  onContinue,
  onSkip,
  onBack,
}: {
  states: Partial<Record<AgentId, AgentState>>;
  busy: Partial<Record<AgentId, boolean>>;
  sync: SyncPillState | null;
  backDisabled?: boolean;
  onConnect: (row: AgentRow) => void;
  onSetUp: (row: AgentRow) => void;
  onContinue: () => void;
  onSkip: () => void;
  onBack: () => void;
}) {
  const heading = useRef<HTMLHeadingElement>(null);
  const step = useOnboardingStep("agents");
  useEffect(() => {
    heading.current?.focus({ preventScroll: true });
  }, []);
  const ready = agentRows.some(
    ({ id }) => states[id] === "connected" || states[id] === "copied",
  );
  return (
    <OnboardingShell
      dot={3}
      status={<SyncPill state={sync} />}
      title="Which agents should use your library?"
      titleRef={heading}
      headline={"Your library,\nin every agent"}
      visual={<AgentsVisual />}
      footer={
        <OnboardingFooter
          backDisabled={backDisabled}
          onBack={() => {
            onboardingEvents.control("agents", "back");
            onBack();
          }}
        >
          <button
            type="button"
            className="ob-skip"
            onClick={() => {
              onboardingEvents.control("agents", "skip");
              step.skipped();
              onSkip();
            }}
          >
            Skip
          </button>
          <OnboardingButton
            variant="primary"
            disabled={!ready}
            onClick={() => {
              onboardingEvents.control("agents", "continue");
              step.completed();
              onContinue();
            }}
          >
            Try a prompt
          </OnboardingButton>
        </OnboardingFooter>
      }
    >
      <section className="ob-agents" aria-labelledby="ob-agents-heading">
        <header>
          <h2 id="ob-agents-heading">Agents</h2>
        </header>
        <ul className="ob-agents__list">
          {agentRows.map((row) => {
            const state = states[row.id] ?? "idle";
            return (
              <li
                key={row.id}
                className="ob-agents__row"
                data-unavailable={state === "unavailable" ? "" : undefined}
              >
                <span className="ob-agents__who">
                  <span className="ob-agents__logo">
                    <img
                      src={onboardingArt(`agents/row-${row.logo}.svg`)}
                      alt=""
                    />
                  </span>
                  <span className="ob-agents__name">
                    <b>{row.name}</b>
                    {row.tag && <span>{row.tag}</span>}
                  </span>
                </span>
                <Control
                  row={row}
                  state={state}
                  busy={Boolean(busy[row.id])}
                  onConnect={() => {
                    onboardingEvents.control(
                      "agents",
                      state === "failed" ? "agent_retry" : "agent_connect",
                      row.id,
                    );
                    onConnect(row);
                  }}
                  onSetUp={() => {
                    onboardingEvents.control("agents", "agent_setup", row.id);
                    onSetUp(row);
                  }}
                />
              </li>
            );
          })}
        </ul>
        <i className="ob-agents__fade" />
      </section>
    </OnboardingShell>
  );
}
