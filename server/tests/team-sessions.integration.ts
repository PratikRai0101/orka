import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";

await test(
  "compact team sessions stage and publish for every accepted provider on PostgreSQL",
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
        "^TestTeamCompactSession",
        "./internal/server",
      ],
      {
        env: { ...process.env, TEST_DATABASE_URL: process.env.DATABASE_URL },
        stdio: "inherit",
      },
    );
  },
);
