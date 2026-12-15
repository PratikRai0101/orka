import assert from "node:assert/strict";
import { test } from "node:test";
import {
  chmod,
  copyFile,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import plugin, { type Context } from "../plugins/orka/opencode/index.js";

type Handler = (event: never) => unknown;
type Session = { parentID?: string; fork?: unknown; time: { busy?: unknown } };
type Message = {
  role?: string;
  metadata?: Record<string, unknown>;
  content?: unknown;
};

/** A temporary folder with an executable that records each hook call. */
async function fakeOrka(body = "") {
  const directory = await mkdtemp(join(tmpdir(), "orka-opencode-plugin-"));
  const command = join(directory, "orka");
  const log = join(directory, "calls");
  await writeFile(
    command,
    `#!/bin/sh
input=$(cat)
printf '%s\\t%s\\n' "$*" "$input" >> '${log}'
${body}
case "$input" in
  *'"hook_event_name":"SessionStart"'*) printf '{"hookSpecificOutput":{"additionalContext":"start context"}}' ;;
  *'"hook_event_name":"UserPromptSubmit"'*) printf '{"hookSpecificOutput":{"additionalContext":"prompt context"}}' ;;
  *) printf '{}' ;;
esac
`,
  );
  await chmod(command, 0o755);
  const calls = async () =>
    (await readFile(log, "utf8").catch(() => ""))
      .split("\n")
      .filter(Boolean)
      .map((line) => {
        const [args, input] = line.split("\t");
        return { args, input: JSON.parse(input ?? "{}") };
      });
  return { directory, command, calls };
}

/** An OpenCode host with one directory instance, sessions and an event stream. */
async function host(
  options: Record<string, unknown>,
  sessions: Record<string, Session> = {},
  load: typeof plugin = plugin,
) {
  const hooks = new Map<string, Handler>();
  const queue: { type: string; data: { sessionID: string } }[] = [];
  let wake = () => {};
  const ctx: Context = {
    location: { directory: "/work/project" },
    options,
    session: {
      get: async ({ sessionID }) => sessions[sessionID] ?? { time: {} },
      hook: async (name: string, handler: Handler) => {
        hooks.set(name, handler);
      },
    },
    event: {
      async *subscribe({ signal }) {
        while (!signal.aborted) {
          const next = queue.shift();
          if (next) yield next;
          else await new Promise<void>((resolve) => (wake = resolve));
        }
      },
    },
  };
  const dispose = await load.setup(ctx);
  const prompt = async (sessionID: string, text: string) => {
    const event: {
      sessionID: string;
      prompt: { text: string };
      metadata?: Record<string, unknown>;
    } = { sessionID, prompt: { text } };
    await (hooks.get("prompt") as (event: unknown) => Promise<void>)(event);
    return event;
  };
  const context = (messages: Message[]) =>
    (hooks.get("context") as (event: unknown) => void)({ messages });
  const emit = (type: string, sessionID: string) => {
    queue.push({ type, data: { sessionID } });
    wake();
  };
  return { prompt, context, emit, dispose };
}

const waitFor = async (check: () => Promise<boolean>) => {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (await check()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.fail("timed out");
};

await test("the first prompt runs SessionStart and UserPromptSubmit and keeps their context in metadata", async () => {
  const orka = await fakeOrka();
  try {
    const opencode = await host({ command: orka.command, profile: "work" });
    const first = await opencode.prompt("ses_1", "Check signing");
    assert.deepEqual(first.metadata, {
      orka: { additionalContext: "start context\n\nprompt context" },
    });
    const second = await opencode.prompt("ses_1", "And again");
    assert.deepEqual(second.metadata, {
      orka: { additionalContext: "prompt context" },
    });
    const calls = await orka.calls();
    assert.equal(calls.length, 3);
    for (const call of calls)
      assert.equal(call.args, "--profile work --orka-hook opencode");
    assert.deepEqual(
      calls
        .map(({ input }) => input)
        .sort((a, b) =>
          `${a.hook_event_name}${a.prompt}`.localeCompare(
            `${b.hook_event_name}${b.prompt}`,
          ),
        ),
      [
        {
          cwd: "/work/project",
          session_id: "ses_1",
          hook_event_name: "SessionStart",
          source: "startup",
        },
        {
          cwd: "/work/project",
          session_id: "ses_1",
          hook_event_name: "UserPromptSubmit",
          prompt: "And again",
        },
        {
          cwd: "/work/project",
          session_id: "ses_1",
          hook_event_name: "UserPromptSubmit",
          prompt: "Check signing",
        },
      ],
    );
    opencode.dispose();
  } finally {
    await rm(orka.directory, { recursive: true, force: true });
  }
});

await test("the context hook appends stored context to its own user message only", async () => {
  const opencode = await host({});
  const context = { orka: { additionalContext: "remembered" } };
  const messages: Message[] = [
    {
      role: "user",
      metadata: context,
      content: [{ type: "text", text: "one" }],
    },
    { role: "user", metadata: context, content: "two" },
    { role: "assistant", metadata: context, content: [] },
    { role: "user", content: [{ type: "text", text: "three" }] },
  ];
  opencode.context(messages);
  const part = {
    type: "text",
    text: "\n\n<orka-context>\nremembered\n</orka-context>",
  };
  assert.deepEqual(messages[0]?.content, [{ type: "text", text: "one" }, part]);
  assert.deepEqual(messages[1]?.content, [{ type: "text", text: "two" }, part]);
  assert.deepEqual(messages[2]?.content, []);
  assert.deepEqual(messages[3]?.content, [{ type: "text", text: "three" }]);
  opencode.dispose();
});

await test("resumed and forked sessions start as resume, and subagent sessions are skipped", async () => {
  const orka = await fakeOrka();
  try {
    const opencode = await host(
      { command: orka.command, profile: "default" },
      {
        ses_busy: { time: { busy: 1 } },
        ses_fork: { fork: { sessionID: "ses_busy" }, time: {} },
        ses_child: { parentID: "ses_busy", time: {} },
      },
    );
    await opencode.prompt("ses_busy", "one");
    await opencode.prompt("ses_fork", "two");
    const child = await opencode.prompt("ses_child", "three");
    await opencode.prompt("ses_child", "four");
    assert.equal(child.metadata, undefined);
    const starts = (await orka.calls())
      .map(({ input }) => input)
      .filter((input) => input.hook_event_name === "SessionStart");
    assert.deepEqual(
      starts
        .map(({ session_id, source }) => `${session_id} ${source}`)
        .sort((a, b) => a.localeCompare(b)),
      ["ses_busy resume", "ses_fork resume"],
    );
    assert.ok(
      !(await orka.calls()).some(
        ({ input }) => input.session_id === "ses_child",
      ),
    );
    opencode.dispose();
  } finally {
    await rm(orka.directory, { recursive: true, force: true });
  }
});

await test("Stop and SessionEnd reach Orka only for sessions this instance saw", async () => {
  const orka = await fakeOrka();
  try {
    const opencode = await host({ command: orka.command, profile: "default" });
    await opencode.prompt("ses_seen", "hello");
    opencode.emit("session.execution.succeeded", "ses_other");
    opencode.emit("session.execution.succeeded", "ses_seen");
    opencode.emit("session.deleted", "ses_seen");
    opencode.emit("session.execution.failed", "ses_seen");
    const ended = async () =>
      (await orka.calls()).filter(({ input }) =>
        ["Stop", "SessionEnd"].includes(input.hook_event_name),
      );
    await waitFor(async () => (await ended()).length === 2);
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.deepEqual(
      (await ended())
        .map(({ input }) => input)
        .sort((a, b) => a.hook_event_name.localeCompare(b.hook_event_name)),
      [
        {
          cwd: "/work/project",
          session_id: "ses_seen",
          hook_event_name: "SessionEnd",
        },
        {
          cwd: "/work/project",
          session_id: "ses_seen",
          hook_event_name: "Stop",
        },
      ],
    );
    opencode.dispose();
  } finally {
    await rm(orka.directory, { recursive: true, force: true });
  }
});

await test("a failing, oversized or slow Orka never fails or holds the turn past three seconds", async () => {
  const cases = {
    missing: undefined,
    failing: "exit 3",
    oversized: "head -c 1100000 /dev/zero | tr '\\0' 'x'; exit 0",
    invalid: "printf 'not json'; exit 0",
    slow: "sleep 5",
  };
  for (const [name, body] of Object.entries(cases)) {
    const orka = await fakeOrka(body);
    try {
      const command =
        body === undefined ? join(orka.directory, "missing") : orka.command;
      const opencode = await host({ command, profile: "default" });
      const started = Date.now();
      const event = await opencode.prompt(`ses_${name}`, "hello");
      const elapsed = Date.now() - started;
      assert.equal(event.metadata, undefined, name);
      assert.ok(elapsed < 4000, `${name}: ${elapsed} ms`);
      opencode.dispose();
    } finally {
      await rm(orka.directory, { recursive: true, force: true });
    }
  }
});

await test("the installed plugin reads its command and profile from the sidecar", async () => {
  const orka = await fakeOrka();
  try {
    const folder = join(orka.directory, "plugins", "orka");
    await import("node:fs/promises").then(({ mkdir }) =>
      mkdir(folder, { recursive: true }),
    );
    await copyFile("plugins/orka/opencode/index.ts", join(folder, "index.ts"));
    const installed = (
      await import(pathToFileURL(join(folder, "index.ts")).href)
    ).default as typeof plugin;
    const unconfigured = await host({}, {}, installed);
    assert.equal(
      (await unconfigured.prompt("ses_none", "hello")).metadata,
      undefined,
    );
    unconfigured.dispose();
    await writeFile(
      join(folder, "orka-hook.json"),
      JSON.stringify({ command: orka.command, profile: "sidecar" }),
    );
    const configured = await host({}, {}, installed);
    const event = await configured.prompt("ses_sidecar", "hello");
    assert.deepEqual(event.metadata, {
      orka: { additionalContext: "start context\n\nprompt context" },
    });
    assert.ok(
      (await orka.calls()).every(
        ({ args }) => args === "--profile sidecar --orka-hook opencode",
      ),
    );
    configured.dispose();
  } finally {
    await rm(orka.directory, { recursive: true, force: true });
  }
});
