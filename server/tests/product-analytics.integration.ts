import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";

await test(
  "managed product analytics captures only authenticated, successful milestones",
  { timeout: 120_000 },
  () => {
    assert.ok(process.env.DATABASE_URL);
    execFileSync(
      "go",
      [
        "test",
        "-count=1",
        "-run",
        "^TestProductAnalyticsPostgres$",
        "./internal/server",
      ],
      {
        env: {
          ...process.env,
          ORKA_TEST_ANALYTICS_DATABASE_URL: process.env.DATABASE_URL,
        },
        stdio: "inherit",
      },
    );
  },
);
