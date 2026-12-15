import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import test from "node:test";

await test(
  "managed artifact catalog, downloads, and links enforce permissions on PostgreSQL",
  { timeout: 120_000 },
  () => {
    assert.ok(process.env.DATABASE_URL);
    execFileSync(
      "go",
      [
        "test",
        "-count=1",
        "-run",
        "^TestArtifactLibraryPostgres$",
        "./internal/server",
      ],
      {
        env: {
          ...process.env,
          ORKA_TEST_ARTIFACT_DATABASE_URL: process.env.DATABASE_URL,
        },
        stdio: "inherit",
      },
    );
  },
);
