// Orka context for OpenCode 2.4 or later. Orka installs this file as
// $XDG_CONFIG_HOME/opencode/plugins/orka/index.ts (~/.config by default) with
// orka-hook.json beside it: { "command": "<Orka executable>", "profile": "<profile>" }.
// Options from an opencode.json "plugins" entry take precedence over the sidecar.
//
// It runs `<command> --profile <profile> --orka-hook opencode` with Orka's hook JSON on stdin:
//   SessionStart      first prompt of a session this instance has not seen ("resume" if it ran before or is a fork)
//   UserPromptSubmit  every user prompt, with its text
//   Stop              session.execution.succeeded, failed or interrupted
//   SessionEnd        session.deleted
// The returned additionalContext is stored in the user message's metadata, which OpenCode
// does not send to the model, and the `context` hook appends it to that message on every
// model call. Tool continuations, later turns and restarts send the same bytes, and the
// prompt text is unchanged. Subagent sessions are skipped.
//
// OpenCode fails a turn when a session hook throws and waits for a hook without a time
// limit, so every failure is swallowed and Orka is stopped after three seconds. The
// default export needs only `id` and `setup`; OpenCode's `Plugin.define` returns its
// argument unchanged, so the file does not import the host module.
import { spawn } from "node:child_process";
import { readFileSync } from "node:fs";
import { fileURLToPath } from "node:url";

const TIMEOUT_MS = 3000;
// OpenCode stores and re-sends whatever is injected, with no limit of its own.
const MAX_OUTPUT_BYTES = 1_000_000;
const KEY = "orka";
const EVENTS = [
  "session.execution.succeeded",
  "session.execution.failed",
  "session.execution.interrupted",
  "session.deleted",
];

type Payload = Record<string, unknown>;
interface Settings {
  command: string;
  profile: string;
}
interface PromptEvent {
  sessionID: string;
  prompt: { text: string };
  metadata?: Record<string, unknown>;
}
interface ContextMessage {
  role?: string;
  metadata?: { [KEY]?: { additionalContext?: unknown } };
  content?: unknown;
}
interface SessionEvent {
  type: string;
  data: { sessionID: string };
}
export interface Context {
  location: { directory: string };
  options: Readonly<Record<string, unknown>>;
  session: {
    get: (input: { sessionID: string }) => Promise<{
      parentID?: string;
      fork?: unknown;
      time: { busy?: unknown };
    }>;
    hook: {
      (
        name: "prompt",
        handler: (event: PromptEvent) => Promise<void>,
      ): Promise<unknown>;
      (
        name: "context",
        handler: (event: { messages: ContextMessage[] }) => void,
      ): Promise<unknown>;
    };
  };
  event: {
    subscribe: (input: {
      types: string[];
      signal: AbortSignal;
    }) => AsyncIterable<SessionEvent>;
  };
}

function settings(options: Readonly<Record<string, unknown>>) {
  let file: Record<string, unknown> = {};
  try {
    const sidecar = new URL("./orka-hook.json", import.meta.url);
    file = JSON.parse(readFileSync(fileURLToPath(sidecar), "utf8"));
  } catch {
    // No sidecar: only options from the OpenCode config apply.
  }
  const command = options.command ?? file.command;
  const profile = options.profile ?? file.profile;
  return typeof command === "string" &&
    command &&
    typeof profile === "string" &&
    profile
    ? ({ command, profile } satisfies Settings)
    : undefined;
}

const argumentsFor = (config: Settings) => [
  "--profile",
  config.profile,
  "--orka-hook",
  "opencode",
];

/** Runs the hook and resolves with its additionalContext, or undefined on any failure or after the timeout. */
function ask(config: Settings | undefined, payload: Payload) {
  if (!config) return Promise.resolve(undefined);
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
      const stop = () => {
        child.kill("SIGKILL");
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

/** Starts the hook without waiting. Detached, so a one-shot `opencode run` server exiting does not kill it. */
function notify(config: Settings | undefined, payload: Payload) {
  if (!config) return;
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
    // Orka could not start; OpenCode carries on.
  }
}

export default {
  id: "orka",
  async setup(ctx: Context) {
    const cwd = ctx.location.directory;
    // One instance runs per directory, but session events reach every
    // instance, so it acts only on sessions it has seen.
    const started = new Set<string>();
    const children = new Set<string>();
    const payload = (
      event: string,
      sessionID: string,
      extra: Payload = {},
    ): Payload => ({
      cwd,
      session_id: sessionID,
      hook_event_name: event,
      ...extra,
    });

    await ctx.session.hook("prompt", async (event) => {
      try {
        if (children.has(event.sessionID)) return;
        let source: "startup" | "resume" | undefined;
        if (!started.has(event.sessionID)) {
          const info = await ctx.session.get({ sessionID: event.sessionID });
          if (info.parentID) {
            children.add(event.sessionID);
            return;
          }
          started.add(event.sessionID);
          source = info.time.busy || info.fork ? "resume" : "startup";
        }
        const config = settings(ctx.options);
        const texts = await Promise.all([
          source
            ? ask(config, payload("SessionStart", event.sessionID, { source }))
            : undefined,
          ask(
            config,
            payload("UserPromptSubmit", event.sessionID, {
              prompt: event.prompt.text,
            }),
          ),
        ]);
        const additionalContext = texts.filter(Boolean).join("\n\n");
        if (additionalContext)
          event.metadata = { ...event.metadata, [KEY]: { additionalContext } };
      } catch {
        // A throwing hook would fail the turn, so the prompt goes on without context.
      }
    });

    await ctx.session.hook("context", (event) => {
      try {
        for (const message of event.messages) {
          const text =
            message.role === "user"
              ? message.metadata?.[KEY]?.additionalContext
              : undefined;
          if (typeof text !== "string" || !text) continue;
          // OpenAI-compatible providers join text parts without a separator.
          const part = {
            type: "text",
            text: `\n\n<orka-context>\n${text}\n</orka-context>`,
          };
          if (Array.isArray(message.content)) message.content.push(part);
          else if (typeof message.content === "string")
            message.content = [{ type: "text", text: message.content }, part];
        }
      } catch {
        // A throwing hook would fail the model call, so it goes without context.
      }
    });

    const controller = new AbortController();
    void (async () => {
      try {
        for await (const event of ctx.event.subscribe({
          types: EVENTS,
          signal: controller.signal,
        })) {
          const sessionID = event.data.sessionID;
          if (!started.has(sessionID)) continue;
          const ended = event.type === "session.deleted";
          if (ended) started.delete(sessionID);
          notify(
            settings(ctx.options),
            payload(ended ? "SessionEnd" : "Stop", sessionID),
          );
        }
      } catch {
        // The subscription ends when the plugin unloads.
      }
    })();
    return () => controller.abort();
  },
};
