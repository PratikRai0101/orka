import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";

// These Go tests skip without a database, so run them where one exists.
await test(
  "Only me items keep their owner, their project and one copy after publishing",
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
        "^Test(OneSpace|PrivateCloud|TeamCompactSession)",
        "./internal/server",
      ],
      {
        env: { ...process.env, TEST_DATABASE_URL: process.env.DATABASE_URL },
        stdio: "inherit",
      },
    );
  },
);
