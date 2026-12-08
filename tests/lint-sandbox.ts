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

export async function lintRuleIds(code: string, path: string) {
  mkdirSync(dirname(join(sandbox, path)), { recursive: true });
  writeFileSync(join(sandbox, path), code);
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
        path,
      ],
      { cwd: sandbox, encoding: "utf8" },
    );
    assert.notEqual(result.status, 2, result.stdout + result.stderr);
    assert.ok(result.stdout.startsWith("{"), result.stdout + result.stderr);
    const { diagnostics } = JSON.parse(result.stdout) as {
      diagnostics: { code: string }[];
    };
    return diagnostics.map(({ code }) => code);
  } finally {
    rmSync(join(sandbox, path));
  }
}
