import assert from "node:assert/strict";
import { test } from "node:test";
import {
  chmod,
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  rm,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { pathToFileURL } from "node:url";
import type extension from "../plugins/orka/pi/index.js";

// The extension keeps Pi's types to itself, within the syntax Pi's loader
// was checked against.
type ExtensionAPI = Parameters<typeof extension>[0];
type Context = Parameters<Parameters<ExtensionAPI["on"]>[1]>[1];
type Handler = (event: unknown, ctx: Context) => unknown;
const PARENT = "ORKA_PI_PARENT_PID";

/**
 * A temporary agent folder with the extension installed as Orka installs it,
 * and an executable that records each hook call.
 */
async function installed(body = "", sidecar?: unknown) {
  const directory = await mkdtemp(join(tmpdir(), "orka-pi-extension-"));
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
  const folder = join(directory, "agent", "extensions", "orka");
  await mkdir(folder, { recursive: true });
  await copyFile("plugins/orka/pi/index.ts", join(folder, "index.ts"));
  if (sidecar !== null)
    await writeFile(
      join(folder, "orka-hook.json"),
      JSON.stringify(sidecar ?? { command, profile: "work" }),
    );
  const load = (await import(pathToFileURL(join(folder, "index.ts")).href))
    .default as typeof extension;
  const calls = async () =>
    (await readFile(log, "utf8").catch(() => ""))
      .split("\n")
      .filter(Boolean)
      .map((line) => {
        const [args, input] = line.split("\t");
        return { args, input: JSON.parse(input ?? "{}") };
      });
  return {
    directory,
    load,
    calls,
    done: () => rm(directory, { recursive: true, force: true }),
  };
}

/** A Pi process that loads the extension, with one session at a time. */
function host(load: typeof extension) {
  const handlers = new Map<string, Handler>();
  const pi: ExtensionAPI = {
    on: (name, handler) => handlers.set(name, handler as Handler),
  };
  load(pi);
  const ctx = (id: string, entries: { type: string }[] = []): Context => ({
    cwd: "/work/project",
    sessionManager: {
      getSessionId: () => id,
      getSessionFile: () => `/agent/sessions/--work--/${id}.jsonl`,
      getEntries: () => entries,
    },
  });
  const emit = (name: string, event: unknown, context: Context) =>
    handlers.get(name)?.(event, context);
  return { handlers, ctx, emit };
}

const waitFor = async (check: () => Promise<boolean>) => {
  for (let attempt = 0; attempt < 100; attempt++) {
    if (await check()) return;
    await new Promise((resolve) => setTimeout(resolve, 50));
  }
  assert.fail("timed out");
};

const message = (text: string) => ({
  message: {
    customType: "orka-context",
    content: `<orka-context>\n${text}\n</orka-context>`,
    display: false,
  },
});

await test("the first prompt waits for SessionStart and UserPromptSubmit together and adds one hidden message", async () => {
  const orka = await installed();
  try {
    const pi = host(orka.load);
    const session = pi.ctx("pi-first");
    pi.emit("session_start", { reason: "startup" }, session);
    assert.deepEqual(
      await pi.emit(
        "before_agent_start",
        { prompt: "Check signing", messageType: "user" },
        session,
      ),
      message("start context\n\nprompt context"),
    );
    assert.deepEqual(
      await pi.emit("before_agent_start", { prompt: "And again" }, session),
      message("prompt context"),
    );
    const calls = await orka.calls();
    assert.equal(calls.length, 3);
    for (const call of calls)
      assert.equal(call.args, "--profile work --orka-hook pi");
    const base = {
      cwd: "/work/project",
      session_id: "pi-first",
      transcript_path: "/agent/sessions/--work--/pi-first.jsonl",
    };
    assert.deepEqual(
      calls
        .map(({ input }) => input)
        .sort((a, b) =>
          `${a.hook_event_name}${a.prompt}`.localeCompare(
            `${b.hook_event_name}${b.prompt}`,
          ),
        ),
      [
        { ...base, hook_event_name: "SessionStart", source: "startup" },
        { ...base, hook_event_name: "UserPromptSubmit", prompt: "And again" },
        {
          ...base,
          hook_event_name: "UserPromptSubmit",
          prompt: "Check signing",
        },
      ],
    );
  } finally {
    await orka.done();
  }
});

await test("resumed, forked and continued sessions start as resume, and a reload announces only an unseen session", async () => {
  const orka = await installed();
  try {
    const pi = host(orka.load);
    const starts = [
      ["pi-resume", "resume", []],
      ["pi-fork", "fork", []],
      ["pi-continue", "startup", [{ type: "message" }]],
      ["pi-new", "new", [{ type: "model_change" }]],
      ["pi-new", "reload", []],
      ["pi-installed-while-running", "reload", []],
    ] as const;
    for (const [id, reason, entries] of starts)
      pi.emit("session_start", { reason }, pi.ctx(id, [...entries]));
    const started = async () =>
      (await orka.calls())
        .map(({ input }) => `${input.session_id} ${input.source}`)
        .sort((a, b) => a.localeCompare(b));
    const expected = [
      "pi-continue resume",
      "pi-fork resume",
      "pi-installed-while-running startup",
      "pi-new startup",
      "pi-resume resume",
    ];
    await waitFor(async () => (await started()).length === expected.length);
    assert.deepEqual(await started(), expected);
  } finally {
    await orka.done();
  }
});

await test("a run started by an extension message gets no UserPromptSubmit", async () => {
  const orka = await installed();
  try {
    const pi = host(orka.load);
    const session = pi.ctx("pi-custom");
    assert.equal(
      await pi.emit(
        "before_agent_start",
        { prompt: "from an extension", messageType: "custom" },
        session,
      ),
      undefined,
    );
    assert.deepEqual(await orka.calls(), []);
  } finally {
    await orka.done();
  }
});

await test("Stop and SessionEnd reach Orka without waiting, and a reload ends nothing", async () => {
  const orka = await installed();
  try {
    const pi = host(orka.load);
    const session = pi.ctx("pi-ending");
    pi.emit("session_start", { reason: "startup" }, session);
    assert.equal(pi.emit("agent_settled", {}, session), undefined);
    pi.emit("session_shutdown", { reason: "reload" }, session);
    pi.emit("session_shutdown", { reason: "quit" }, session);
    const ended = async () =>
      (await orka.calls())
        .map(({ input }) => input)
        .filter((input) =>
          ["Stop", "SessionEnd"].includes(input.hook_event_name),
        );
    await waitFor(async () => (await ended()).length === 2);
    await new Promise((resolve) => setTimeout(resolve, 200));
    assert.deepEqual(
      (await ended())
        .map(({ hook_event_name, reason }) => `${hook_event_name} ${reason}`)
        .sort((a, b) => a.localeCompare(b)),
      ["SessionEnd quit", "Stop undefined"],
    );
    // After quitting, the same session announces itself again.
    pi.emit("session_start", { reason: "reload" }, session);
    await waitFor(
      async () =>
        (await orka.calls()).filter(
          ({ input }) => input.hook_event_name === "SessionStart",
        ).length === 2,
    );
  } finally {
    await orka.done();
  }
});

await test("a Pi started from this one stays silent", async () => {
  const orka = await installed();
  const own = process.env[PARENT];
  try {
    process.env[PARENT] = "1";
    const child = host(orka.load);
    assert.equal(child.handlers.size, 0);
    assert.equal(process.env[PARENT], "1");
  } finally {
    if (own === undefined) delete process.env[PARENT];
    else process.env[PARENT] = own;
    await orka.done();
  }
  const parent = await installed();
  try {
    delete process.env[PARENT];
    assert.equal(host(parent.load).handlers.size, 4);
    assert.equal(process.env[PARENT], String(process.pid));
  } finally {
    await parent.done();
  }
});

await test("a failing, oversized or slow Orka never fails or holds the prompt past three seconds", async () => {
  const cases = {
    missing: undefined,
    failing: "exit 3",
    oversized: "head -c 1100000 /dev/zero | tr '\\0' 'x'; exit 0",
    invalid: "printf 'not json'; exit 0",
    slow: "sleep 5",
  };
  for (const [name, body] of Object.entries(cases)) {
    const orka = await installed(
      body,
      body === undefined
        ? { command: "/missing/orka", profile: "work" }
        : undefined,
    );
    try {
      const pi = host(orka.load);
      const session = pi.ctx(`pi-${name}`);
      pi.emit("session_start", { reason: "startup" }, session);
      const started = Date.now();
      const result = await pi.emit(
        "before_agent_start",
        { prompt: "hello" },
        session,
      );
      const elapsed = Date.now() - started;
      assert.equal(result, undefined, name);
      assert.ok(elapsed < 4000, `${name}: ${elapsed} ms`);
    } finally {
      await orka.done();
    }
  }
});

await test("the extension loads without a usable sidecar and never throws from its factory", async () => {
  for (const sidecar of [null, { command: "", profile: "work" }, "not json"]) {
    const orka = await installed("", sidecar);
    try {
      if (sidecar === "not json")
        await writeFile(
          join(orka.directory, "agent/extensions/orka/orka-hook.json"),
          "not json",
        );
      assert.equal(host(orka.load).handlers.size, 0);
    } finally {
      await orka.done();
    }
  }
  const orka = await installed();
  try {
    const broken: ExtensionAPI = {
      on: () => {
        throw new Error("Pi changed its API");
      },
    };
    assert.doesNotThrow(() => orka.load(broken));
    // A context Pi changed is swallowed too.
    const pi = host(orka.load);
    const changed = { cwd: "/work/project" } as unknown as Context;
    assert.equal(
      pi.emit("session_start", { reason: "startup" }, changed),
      undefined,
    );
    assert.equal(
      await pi.emit("before_agent_start", { prompt: "hello" }, changed),
      undefined,
    );
    assert.equal(pi.emit("agent_settled", {}, changed), undefined);
  } finally {
    await orka.done();
  }
});
