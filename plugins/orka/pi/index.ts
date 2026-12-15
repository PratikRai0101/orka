// Orka context for Pi 1.6 or later. Orka installs this file as
// <agent dir>/extensions/orka/index.ts ($PI_CODING_AGENT_DIR, or ~/.pi/agent) with
// orka-hook.json beside it: { "command": "<Orka executable>", "profile": "<profile>" }.
//
// It runs `<command> --profile <profile> --orka-hook pi` with Orka's hook JSON on stdin:
//   SessionStart      session_start: startup or new, or resume for a resumed, forked or
//                     continued session; a reload only for a session this process hasn't announced
//   UserPromptSubmit  before_agent_start for a user prompt, awaited together with SessionStart
//   Stop              agent_settled: a run that completed, failed or was aborted
//   SessionEnd        session_shutdown: quit, or leaving the session for new, resume or fork
// The returned additionalContext goes to the model as one hidden custom message after the
// prompt. Pi stores it in the session and sends it again on every later request.
//
// Pi refuses to start when an extension fails to load, and waits for a handler without a
// time limit, so nothing here throws and Orka is stopped after three seconds. Stop and
// SessionEnd are detached, so they never delay Pi and still arrive after it exits. A Pi
// started from this one, such as a subagent or `pi` run by a tool, stays silent. The file
// declares the few host types it uses instead of importing Pi's package.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const TIMEOUT_MS = 3000;
// Pi stores and re-sends whatever is injected, with no limit of its own.
const MAX_OUTPUT_BYTES = 1_000_000;
const CUSTOM_TYPE = "orka-context";
// Set by the top-level Pi process. A Pi started from it inherits the variable.
const PARENT = "ORKA_PI_PARENT_PID";
// Sessions this process announced. /reload imports the extension afresh, so the set
// lives on globalThis; a reload that loads it for the first time still announces.
const ANNOUNCED = Symbol.for("orka.pi.announced");

type Payload = Record<string, unknown>;
type Settings = { command: string; profile: string };
type Context = {
  cwd: string;
  sessionManager: {
    getSessionId: () => string;
    getSessionFile: () => string | undefined;
    getEntries: () => readonly { type: string }[];
  };
};
type Events = {
  session_start: { reason: string };
  before_agent_start: { prompt: string; messageType?: string };
  agent_settled: unknown;
  session_shutdown: { reason: string };
};
type ExtensionAPI = {
  on: <Name extends keyof Events>(
    name: Name,
    handler: (event: Events[Name], ctx: Context) => unknown,
  ) => void;
};

function settings(): Settings | undefined {
  try {
    const sidecar = join(
      dirname(fileURLToPath(import.meta.url)),
      "orka-hook.json",
    );
    const { command, profile } = JSON.parse(readFileSync(sidecar, "utf8"));
    return typeof command === "string" &&
      command &&
      typeof profile === "string" &&
      profile
      ? { command, profile }
      : undefined;
  } catch {
    return undefined;
  }
}

const argumentsFor = (config: Settings) => [
  "--profile",
  config.profile,
  "--orka-hook",
  "pi",
];

/** Runs the hook and resolves with its additionalContext, or undefined on any failure or after the timeout. */
function ask(config: Settings, payload: Payload) {
  return new Promise<string | undefined>((resolve) => {
    let done = false;
    let timer: ReturnType<typeof setTimeout> | undefined;
    const finish = (value?: string) => {
      if (done) return;
      done = true;
      clearTimeout(timer);
      resolve(value);
    };
    try {
      const child = spawn(config.command, argumentsFor(config), {
        stdio: ["pipe", "pipe", "ignore"],
      });
      // Also drop the pipe and the handle: anything the hook left running
      // could otherwise keep the pipe open and hold Pi's exit until it ends.
      const stop = () => {
        try {
          child.kill("SIGKILL");
          child.stdout.destroy();
          child.unref();
        } catch {
          // The child is already gone.
        }
        finish();
      };
      timer = setTimeout(stop, TIMEOUT_MS);
      let size = 0;
      const parts: Buffer[] = [];
      child.stdout.on("data", (part: Buffer) => {
        size += part.length;
        if (size > MAX_OUTPUT_BYTES) return stop();
        parts.push(part);
      });
      child.on("error", () => finish());
      child.on("close", (code) => {
        if (code !== 0) return finish();
        try {
          const text = JSON.parse(Buffer.concat(parts).toString("utf8"))
            ?.hookSpecificOutput?.additionalContext;
          finish(typeof text === "string" && text.trim() ? text : undefined);
        } catch {
          finish();
        }
      });
      child.stdin.on("error", () => {});
      child.stdin.end(JSON.stringify(payload));
    } catch {
      finish();
    }
  });
}

/** Starts the hook without waiting. Detached and unreferenced, so Pi exiting neither waits for it nor kills it. */
function notify(config: Settings, payload: Payload) {
  try {
    const child = spawn(config.command, argumentsFor(config), {
      stdio: ["pipe", "ignore", "ignore"],
      detached: true,
    });
    const timer = setTimeout(() => child.kill("SIGKILL"), TIMEOUT_MS);
    timer.unref();
    child.on("error", () => clearTimeout(timer));
    child.on("close", () => clearTimeout(timer));
    child.stdin.on("error", () => {});
    child.stdin.end(JSON.stringify(payload));
    child.unref();
  } catch {
    // Orka could not start; Pi carries on.
  }
}

export default function orka(pi: ExtensionAPI) {
  try {
    register(pi);
  } catch {
    // Pi would refuse to start, so it starts without Orka's context instead.
  }
}

function register(pi: ExtensionAPI) {
  const inherited = process.env[PARENT];
  if (inherited && inherited !== String(process.pid)) return;
  process.env[PARENT] = String(process.pid);
  const config = settings();
  if (!config) return;
  const shared = globalThis as unknown as Record<
    symbol,
    Set<string> | undefined
  >;
  const announced = (shared[ANNOUNCED] ??= new Set<string>());
  // SessionStart's answer, delivered with the session's first run.
  let pending: Promise<string | undefined> | undefined;

  const payload = (
    ctx: Context,
    event: string,
    extra: Payload = {},
  ): Payload => {
    const file = ctx.sessionManager.getSessionFile();
    return {
      cwd: ctx.cwd,
      session_id: ctx.sessionManager.getSessionId(),
      ...(file ? { transcript_path: file } : {}),
      hook_event_name: event,
      ...extra,
    };
  };

  pi.on("session_start", (event, ctx) => {
    try {
      // A reload rebuilds the extension for a session Orka has usually seen.
      const id = ctx.sessionManager.getSessionId();
      if (event.reason === "reload" && announced.has(id)) return;
      announced.add(id);
      const resumed =
        event.reason === "resume" ||
        event.reason === "fork" ||
        ctx.sessionManager.getEntries().some(({ type }) => type === "message");
      pending = ask(
        config,
        payload(ctx, "SessionStart", {
          source: resumed ? "resume" : "startup",
        }),
      );
    } catch {
      // The session goes on without Orka's context.
    }
  });

  pi.on("before_agent_start", async (event, ctx) => {
    try {
      // Both run at once, so a first prompt waits at most three seconds even
      // while SessionStart, sent just before it, is still running.
      const asks = [pending ?? Promise.resolve(undefined)];
      pending = undefined;
      // A "custom" run comes from an extension message, not the person. Before
      // Pi 1.2 the field is absent and every run is a prompt.
      if (event.messageType !== "custom")
        asks.push(
          ask(
            config,
            payload(ctx, "UserPromptSubmit", { prompt: event.prompt }),
          ),
        );
      const text = (await Promise.all(asks)).filter(Boolean).join("\n\n");
      if (text)
        return {
          message: {
            customType: CUSTOM_TYPE,
            content: `<orka-context>\n${text}\n</orka-context>`,
            display: false,
          },
        };
    } catch {
      // The prompt goes on without context.
    }
    return undefined;
  });

  pi.on("agent_settled", (_event, ctx) => {
    try {
      notify(config, payload(ctx, "Stop"));
    } catch {
      // Orka misses this turn's end; its process check still applies.
    }
  });

  pi.on("session_shutdown", (event, ctx) => {
    try {
      if (event.reason === "reload") return;
      announced.delete(ctx.sessionManager.getSessionId());
      notify(config, payload(ctx, "SessionEnd", { reason: event.reason }));
    } catch {
      // Orka misses this session's end; its process check still applies.
    }
  });
}
