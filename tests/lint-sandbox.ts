import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import {
  mkdirSync,
  mkdtempSync,
  rmSync,
  symlinkSync,
  writeFileSync,
} from "node:fs";
import { tmpdir } from "node:os";
import { dirname, join } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const sandbox = mkdtempSync(join(tmpdir(), "orka-lint-"));
for (const entry of [
  ".oxlintrc.json",
  "scripts",
  "node_modules",
  "tsconfig.json",
  "package.json",
])
  symlinkSync(join(root, entry), join(sandbox, entry));
process.once("exit", () => rmSync(sandbox, { recursive: true, force: true }));

type Pending = {
  code: string;
  path: string;
  resolve: (rules: string[]) => void;
  reject: (error: unknown) => void;
};
let queue: Pending[] = [];
let samples = 0;

function lintRound(round: Pending[]) {
  for (const { code, path } of round) {
    mkdirSync(dirname(join(sandbox, path)), { recursive: true });
    writeFileSync(join(sandbox, path), code);
  }
  try {
    const result = spawnSync(
      "bun",
      [
        "lint",
        "--no-script",
        "--no-type-aware",
        "--exit-on-fatal-error",
        "--format",
        "json",
        ...round.map(({ path }) => path),
      ],
      { cwd: sandbox, encoding: "utf8" },
    );
    assert.notEqual(result.status, 2, result.stdout + result.stderr);
    assert.ok(result.stdout.startsWith("{"), result.stdout + result.stderr);
    const { diagnostics } = JSON.parse(result.stdout) as {
      diagnostics: { code: string; filename: string }[];
    };
    for (const pending of round)
      pending.resolve(
        diagnostics
          .filter(({ filename }) => filename === pending.path)
          .map(({ code }) => code),
      );
  } catch (error) {
    for (const pending of round) pending.reject(error);
  } finally {
    for (const { path } of round) rmSync(join(sandbox, path), { force: true });
  }
}

function flush() {
  let rest = queue;
  queue = [];
  while (rest.length > 0) {
    const paths = new Set<string>();
    const round: Pending[] = [];
    const later: Pending[] = [];
    for (const pending of rest)
      if (paths.has(pending.path)) later.push(pending);
      else {
        paths.add(pending.path);
        round.push(pending);
      }
    lintRound(round);
    rest = later;
  }
}

/**
 * Calls made in the same turn of the event loop share one `bun lint` run, and
 * each `zz-lint-sample` file gets its own name so they can.
 */
export function lintRuleIds(code: string, file: string) {
  const path = file.replace("zz-lint-sample", `zz-lint-sample-${++samples}`);
  if (queue.length === 0) setImmediate(flush);
  return new Promise<string[]>((resolve, reject) =>
    queue.push({ code, path, resolve, reject }),
  );
}
