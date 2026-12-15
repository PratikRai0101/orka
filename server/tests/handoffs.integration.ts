import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";

await test(
  "handoff storage and lifecycle on PostgreSQL",
  { timeout: 120_000 },
  () => {
    assert.ok(process.env.DATABASE_URL);
    execFileSync(
      "go",
      [
        "test",
        "-race",
        "-count=1",
        "-run",
        "^TestHandoff.*Postgres$",
        "./internal/server",
      ],
      {
        env: {
          ...process.env,
          ORKA_TEST_HANDOFF_DATABASE_URL: process.env.DATABASE_URL,
        },
        stdio: "inherit",
      },
    );
  },
);
