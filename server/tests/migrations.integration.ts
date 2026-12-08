import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import { Pool } from "pg";
import {
  initialMigration,
  legacyMigrationNames,
  LegacySchemaError,
  migrate,
} from "./bridge/migrations.js";

async function database(run: (pool: Pool) => Promise<void>) {
  const admin = new Pool({ connectionString: process.env.DATABASE_URL });
  const name = `orka_migration_${randomUUID().replaceAll("-", "")}`;
  let pool: Pool | undefined;
  try {
    await admin.query(`create database "${name}"`);
    const connection = new URL(process.env.DATABASE_URL!);
    connection.pathname = `/${name}`;
    pool = new Pool({ connectionString: connection.toString() });
    await run(pool);
  } finally {
    await pool?.end();
    try {
      await admin.query(`drop database if exists "${name}"`);
    } finally {
      await admin.end();
    }
  }
}

async function ledger(pool: Pool) {
  return (
    await pool.query("select name from orka.schema_migrations order by name")
  ).rows.map((row) => row.name as string);
}

await test("a fresh server installs the baseline and GitHub migration atomically across concurrent restarts", async () => {
  assert.deepEqual(
    (
      await readdir(
        new URL("../packages/server-core/migrations/", import.meta.url),
      )
    ).filter((name) => name.endsWith(".sql")),
    [
      "001_initial.sql",
      "002_github_repositories.sql",
      "003_email_invitations.sql",
      "004_mcp_operations.sql",
      "005_source_removal.sql",
      "006_github_authorization_completion.sql",
      "007_session_retention.sql",
      "008_project_soft_delete.sql",
      "009_project_tombstones.sql",
      "010_unscored_memory_holds.sql",
      "015_source_remote_key.sql",
      "027_source_merge.sql",
      "029_inbox.sql",
      "030_inbox_message_metadata.sql",
      "031_inbox_replies.sql",
      "032_inbox_source_agent.sql",
      "033_inbox_agent_identity.sql",
    ],
  );
  await database(async (pool) => {
    await Promise.all([migrate(pool), migrate(pool)]);
    assert.deepEqual(await ledger(pool), [
      initialMigration,
      "002_github_repositories.sql",
      "003_email_invitations.sql",
      "004_mcp_operations.sql",
      "005_source_removal.sql",
      "006_github_authorization_completion.sql",
      "007_session_retention.sql",
      "008_project_soft_delete.sql",
      "009_project_tombstones.sql",
      "010_unscored_memory_holds.sql",
      "015_source_remote_key.sql",
      "027_source_merge.sql",
      "029_inbox.sql",
      "030_inbox_message_metadata.sql",
      "031_inbox_replies.sql",
      "032_inbox_source_agent.sql",
      "033_inbox_agent_identity.sql",
    ]);
    assert.equal(
      (
        await pool.query(
          "select count(*) from pg_tables where schemaname='orka'",
        )
      ).rows[0].count,
      "50",
    );
    const project = randomUUID(),
      owner = randomUUID();
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Keep this project',$2)",
      [project, owner],
    );
    await migrate(pool);
    assert.equal(
      (
        await pool.query("select name from orka.projects where id=$1", [
          project,
        ])
      ).rows[0].name,
      "Keep this project",
    );
    assert.deepEqual(await ledger(pool), [
      initialMigration,
      "002_github_repositories.sql",
      "003_email_invitations.sql",
      "004_mcp_operations.sql",
      "005_source_removal.sql",
      "006_github_authorization_completion.sql",
      "007_session_retention.sql",
      "008_project_soft_delete.sql",
      "009_project_tombstones.sql",
      "010_unscored_memory_holds.sql",
      "015_source_remote_key.sql",
      "027_source_merge.sql",
      "029_inbox.sql",
      "030_inbox_message_metadata.sql",
      "031_inbox_replies.sql",
      "032_inbox_source_agent.sql",
      "033_inbox_agent_identity.sql",
    ]);
  });
});

await test("an existing baseline upgrades GitHub tables without replacing projects or sources", async () => {
  await database(async (pool) => {
    await pool.query(
      "create schema orka; create table orka.schema_migrations(name text primary key)",
    );
    await pool.query(
      await readFile(
        new URL(
          "../packages/server-core/migrations/001_initial.sql",
          import.meta.url,
        ),
        "utf8",
      ),
    );
    await pool.query("insert into orka.schema_migrations values($1)", [
      initialMigration,
    ]);
    const project = randomUUID(),
      source = randomUUID();
    await pool.query(
      "insert into orka.projects(id,name,created_by,source_model) values($1,'Existing project',$2,1)",
      [project, randomUUID()],
    );
    await pool.query(
      "insert into orka.project_sources values($1,$2,'Existing source')",
      [project, source],
    );
    await pool.query(
      "insert into orka.invites(token_hash,project_id,expires_at) values('legacy-invite',$1,now()+interval '1 day')",
      [project],
    );
    const legacyClient = randomUUID(),
      legacyFamily = randomUUID(),
      legacyUser = randomUUID();
    await pool.query("insert into orka.mcp_clients values($1,$2)", [
      legacyClient,
      {
        client_id: legacyClient,
        redirect_uris: ["https://assistant.example/callback"],
      },
    ]);
    await pool.query(
      "insert into orka.mcp_tokens(access_hash,refresh_hash,family,client_id,user_id,resource,access_expires_at,refresh_expires_at) values($1,$2,$3,$4,$5,$6,now()+interval '1 hour',now()+interval '1 day')",
      [
        "legacy-access-hash",
        "legacy-refresh-hash",
        legacyFamily,
        legacyClient,
        legacyUser,
        "https://orka.example/mcp",
      ],
    );
    const oldSession = randomUUID();
    const oldHash = "a".repeat(64);
    await pool.query("insert into orka.blobs values($1,$2,12)", [
      project,
      oldHash,
    ]);
    await pool.query("insert into orka.snapshots values($1,$2,1,$3)", [
      project,
      oldSession,
      {
        kind: "session",
        files: [
          { hash: oldHash, size: 12, path: "session.jsonl", executable: false },
        ],
      },
    ]);
    await Promise.all([migrate(pool), migrate(pool)]);
    assert.deepEqual(await ledger(pool), [
      initialMigration,
      "002_github_repositories.sql",
      "003_email_invitations.sql",
      "004_mcp_operations.sql",
      "005_source_removal.sql",
      "006_github_authorization_completion.sql",
      "007_session_retention.sql",
      "008_project_soft_delete.sql",
      "009_project_tombstones.sql",
      "010_unscored_memory_holds.sql",
      "015_source_remote_key.sql",
      "027_source_merge.sql",
      "029_inbox.sql",
      "030_inbox_message_metadata.sql",
      "031_inbox_replies.sql",
      "032_inbox_source_agent.sql",
      "033_inbox_agent_identity.sql",
    ]);
    assert.equal(
      (
        await pool.query(
          "select created_at > now()-interval '1 minute' as fresh from orka.blobs where project_id=$1 and hash=$2",
          [project, oldHash],
        )
      ).rows[0].fresh,
      true,
    );
    assert.equal(
      (
        await pool.query(
          "select count(*)::int as count from orka.session_blob_candidates where project_id=$1 and hash=$2",
          [project, oldHash],
        )
      ).rows[0].count,
      1,
    );
    assert.equal(
      (
        await pool.query(
          "select count(*)::int as count from orka.snapshots where project_id=$1 and resource_id=$2",
          [project, oldSession],
        )
      ).rows[0].count,
      1,
    );
    assert.deepEqual(
      (
        await pool.query(
          "select scopes,client_id,user_id,resource from orka.mcp_tokens where access_hash='legacy-access-hash'",
        )
      ).rows,
      [
        {
          scopes: "orka.read",
          client_id: legacyClient,
          user_id: legacyUser,
          resource: "https://orka.example/mcp",
        },
      ],
    );
    assert.equal(
      (
        await pool.query(
          "select email from orka.invites where token_hash='legacy-invite'",
        )
      ).rows[0].email,
      null,
    );
    assert.deepEqual(
      (
        await pool.query(
          "select id,name,remote_key from orka.project_sources where project_id=$1",
          [project],
        )
      ).rows,
      [{ id: source, name: "Existing source", remote_key: null }],
    );
    assert.equal(
      (await pool.query("select count(*) from orka.source_repositories"))
        .rows[0].count,
      "0",
    );
  });
});

await test("baseline failure rolls back its DDL and ledger without touching pre-existing objects", async () => {
  await database(async (pool) => {
    await pool.query(
      "create schema orka; create view orka.members as select 1 as preserved",
    );
    await assert.rejects(migrate(pool), { code: "42P07" });
    const state = (
      await pool.query(
        "select to_regclass('orka.projects') as project, to_regclass('orka.schema_migrations') as ledger",
      )
    ).rows[0];
    assert.deepEqual(state, { project: null, ledger: null });
    assert.equal(
      (await pool.query("select preserved from orka.members")).rows[0]
        .preserved,
      1,
    );
    await pool.query("drop view orka.members");
    await migrate(pool);
    assert.deepEqual(await ledger(pool), [
      initialMigration,
      "002_github_repositories.sql",
      "003_email_invitations.sql",
      "004_mcp_operations.sql",
      "005_source_removal.sql",
      "006_github_authorization_completion.sql",
      "007_session_retention.sql",
      "008_project_soft_delete.sql",
      "009_project_tombstones.sql",
      "010_unscored_memory_holds.sql",
      "015_source_remote_key.sql",
      "027_source_merge.sql",
      "029_inbox.sql",
      "030_inbox_message_metadata.sql",
      "031_inbox_replies.sql",
      "032_inbox_source_agent.sql",
      "033_inbox_agent_identity.sql",
    ]);
  });
});

await test("resetting a completed historical ledger is explicit and preserves application data", async () => {
  await database(async (pool) => {
    await migrate(pool);
    const project = randomUUID();
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Historical project',$2)",
      [project, randomUUID()],
    );
    const message = randomUUID();
    await pool.query(
      "insert into orka.inbox_messages(id,request_id,author_id,project_id,title,body) values($1,$2,$3,$4,'Retain the handoff','Review this migration')",
      [message, randomUUID(), randomUUID(), project],
    );
    await pool.query("delete from orka.schema_migrations");
    await pool.query(
      "insert into orka.schema_migrations(name) select unnest($1::text[])",
      [[...legacyMigrationNames]],
    );
    await assert.rejects(migrate(pool), LegacySchemaError);
    assert.deepEqual(await ledger(pool), [...legacyMigrationNames]);
    await migrate(pool, { resetLedger: true });
    await migrate(pool, { resetLedger: true });
    assert.deepEqual(await ledger(pool), [
      initialMigration,
      "002_github_repositories.sql",
      "003_email_invitations.sql",
      "004_mcp_operations.sql",
      "005_source_removal.sql",
      "006_github_authorization_completion.sql",
      "007_session_retention.sql",
      "008_project_soft_delete.sql",
      "009_project_tombstones.sql",
      "010_unscored_memory_holds.sql",
      "015_source_remote_key.sql",
      "027_source_merge.sql",
      "029_inbox.sql",
      "030_inbox_message_metadata.sql",
      "031_inbox_replies.sql",
      "032_inbox_source_agent.sql",
      "033_inbox_agent_identity.sql",
    ]);
    assert.equal(
      (
        await pool.query("select name from orka.projects where id=$1", [
          project,
        ])
      ).rows[0].name,
      "Historical project",
    );
    assert.equal(
      (
        await pool.query("select body from orka.inbox_messages where id=$1", [
          message,
        ])
      ).rows[0].body,
      "Review this migration",
    );
  });
});

await test("partial, unknown and missing histories cannot be relabeled as a completed baseline", async () => {
  await database(async (pool) => {
    await migrate(pool);
    for (const name of ["001_workspace.sql", "999_unknown.sql"]) {
      await pool.query("delete from orka.schema_migrations");
      await pool.query("insert into orka.schema_migrations(name) values($1)", [
        name,
      ]);
      await assert.rejects(
        migrate(pool, { resetLedger: true }),
        LegacySchemaError,
      );
      assert.deepEqual(await ledger(pool), [name]);
    }
    await pool.query("drop table orka.schema_migrations");
    await assert.rejects(
      migrate(pool, { resetLedger: true }),
      LegacySchemaError,
    );
    assert.equal(
      (
        await pool.query(
          "select to_regclass('orka.schema_migrations') as ledger",
        )
      ).rows[0].ledger,
      null,
    );
  });
});
