import test from "node:test";
import assert from "node:assert/strict";
import { execFile } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { promisify } from "node:util";
import { Pool } from "pg";
import { Store } from "./bridge/store.js";
import { migrate } from "./bridge/migrations.js";
import { Blobs } from "./fixtures/blobs.js";

const run = promisify(execFile);

await test("new projects have Hosted MCP access, and the script turns it on once for older projects", async () => {
  // The script reports every project in the database, so it gets one of its own.
  const admin = new Pool({ connectionString: process.env.DATABASE_URL });
  const name = `orka_access_${randomUUID().replaceAll("-", "")}`;
  const home = await mkdtemp(join(tmpdir(), "orka-hosted-mcp-access-"));
  let pool: Pool | undefined;
  try {
    await admin.query(`create database "${name}"`);
    const database = new URL(process.env.DATABASE_URL!);
    database.pathname = `/${name}`;
    pool = new Pool({ connectionString: database.href });
    await migrate(pool);
    const store = new Store(pool, new Blobs(home));
    const owner = randomUUID();
    const created = await store.createProject(owner, "Created now");
    const [older, configured, turnedOff, turnedOn] = Array.from(
      { length: 4 },
      () => randomUUID(),
    );
    for (const id of [older, configured, turnedOff, turnedOn])
      await pool.query(
        "insert into orka.projects(id,name,created_by) values($1,'Older',$2)",
        [id, owner],
      );
    await pool.query(
      `insert into orka.hosted_mcp_project_access(project_id,enabled,changed_at)
       values($1,false,'2026-01-01'),($2,true,'2026-01-01')`,
      [turnedOff, turnedOn],
    );
    const access = async () =>
      Object.fromEntries(
        (
          await pool!.query(
            "select project_id,enabled,changed_at from orka.hosted_mcp_project_access",
          )
        ).rows.map((row) => [row.project_id, row]),
      );
    const before = await access();
    assert.equal(before[created].enabled, true);

    const runScript = (projectIds: string | undefined, ...args: string[]) => {
      const env: NodeJS.ProcessEnv = {
        ...process.env,
        PSQL:
          process.env.PSQL ??
          (process.env.PG_BIN ? join(process.env.PG_BIN, "psql") : "psql"),
        ORKA_HOSTED_MCP_PROJECT_IDS: projectIds,
      };
      if (projectIds === undefined) delete env.ORKA_HOSTED_MCP_PROJECT_IDS;
      return run(
        "bash",
        [
          "scripts/enable-hosted-mcp-for-existing-projects.sh",
          ...args,
          database.href,
        ],
        { env },
      );
    };
    const script = (...args: string[]) =>
      runScript(` ${configured} ,`, ...args);
    const section = (output: string, heading: string) =>
      output.split(heading)[1].split(/\n[A-Z]/)[0];

    // Without the API's setting the script can't leave its projects alone,
    // so it refuses to run. An empty value says the API has none.
    await assert.rejects(
      runScript(undefined, "--dry-run"),
      (error: { code?: number; stderr?: string }) =>
        error.code === 2 &&
        error.stderr!.includes("Set ORKA_HOSTED_MCP_PROJECT_IDS"),
    );
    assert.deepEqual(await access(), before);
    const unconfigured = section(
      (await runScript("", "--dry-run")).stdout,
      "Would turn on",
    );
    for (const id of [older, configured])
      assert.ok(unconfigured.includes(id), id);
    assert.deepEqual(await access(), before);

    const dryRun = (await script("--dry-run")).stdout;
    const wouldChange = section(dryRun, "Would turn on");
    assert.ok(wouldChange.includes(older));
    for (const id of [created, configured, turnedOff, turnedOn])
      assert.ok(!wouldChange.includes(id), id);
    assert.ok(section(dryRun, "Left off").includes(turnedOff));
    assert.deepEqual(await access(), before);

    const applied = (await script()).stdout;
    assert.ok(section(applied, "Turned on").includes(older));
    const after = await access();
    assert.equal(after[older].enabled, true);
    assert.equal(after[configured], undefined);
    assert.equal(after[turnedOff].enabled, false);
    for (const id of [created, turnedOff, turnedOn])
      assert.deepEqual(after[id], before[id]);

    const again = (await script()).stdout;
    assert.match(section(again, "Turned on"), /\(0 rows\)/);
    assert.ok(section(again, "Left off").includes(turnedOff));
    assert.deepEqual(await access(), after);
  } finally {
    await pool?.end();
    try {
      await admin.query(`drop database if exists "${name}"`);
    } finally {
      await admin.end();
      await rm(home, { recursive: true, force: true });
    }
  }
});
