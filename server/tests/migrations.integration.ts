import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readdir, readFile } from "node:fs/promises";
import { Pool } from "pg";
import {
  checkManagedMigrations,
  initialMigration,
  legacyMigrationNames,
  LegacySchemaError,
  migrate,
} from "./bridge/migrations.js";

const expectedMigrations = [
  initialMigration,
  "002_github_repositories.sql",
  "003_email_invitations.sql",
  "004_mcp_operations.sql",
  "005_source_removal.sql",
  "006_github_authorization_completion.sql",
  "007_session_retention.sql",
  "008_project_soft_delete.sql",
  "009_project_tombstones.sql",
  "010_desktop_updates.sql",
  "011_private_device_names.sql",
  "012_desktop_update_automation.sql",
  "013_desktop_update_recent_testers.sql",
  "014_dashboard_access.sql",
  "015_source_remote_key.sql",
  "016_artifact_links.sql",
  "017_welcome_email.sql",
  "018_handoffs.sql",
  "019_handoff_blob_writes.sql",
  "020_unscored_memory_holds.sql",
  "021_hosted_mcp.sql",
  "022_private_cloud.sql",
  "023_team_session_blob_intents.sql",
  "024_private_cloud_mcp_read.sql",
  "025_hosted_mcp_project_access.sql",
  "026_hosted_mcp_resource.sql",
  "027_source_merge.sql",
  "028_hosted_mcp_write_scope.sql",
  "029_inbox.sql",
  "030_inbox_message_metadata.sql",
  "031_inbox_replies.sql",
  "032_inbox_source_agent.sql",
  "033_inbox_agent_identity.sql",
  "034_inbox_agent_assignments.sql",
  "035_feedback.sql",
  "036_inbox_images.sql",
  "037_product_feedback.sql",
  "038_snapshot_source_checks.sql",
  "039_private_item_projects.sql",
  "040_handoff_projects.sql",
  "041_cli_credentials.sql",
  "042_knowledge_roles.sql",
  "043_sync_requests.sql",
  "044_resource_retention.sql",
  "045_capture_preferences.sql",
  "046_intake.sql",
  "047_intake_queue.sql",
  "048_agent_seats.sql",
  "049_connection_revert.sql",
  "050_dashboard_metrics_access.sql",
  "051_onboarding_invites_profile.sql",
  "052_sync_request_delivery.sql",
  "053_hosted_mcp_refresh_retry.sql",
];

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

async function installBefore(pool: Pool, target: string) {
  await pool.query(
    "create schema orka; create table orka.schema_migrations(name text primary key)",
  );
  for (const name of expectedMigrations) {
    if (name === target) return;
    const sql = await readFile(
      new URL(`../packages/server-core/migrations/${name}`, import.meta.url),
      "utf8",
    );
    await pool.query(sql);
    await pool.query("insert into orka.schema_migrations values($1)", [name]);
  }
  throw new Error(`Unknown migration ${target}`);
}

async function schemaOf(pool: Pool) {
  const rows = async (sql: string) => (await pool.query(sql)).rows;
  return {
    columns: await rows(
      "select table_name, column_name, data_type, is_nullable, column_default, is_identity from information_schema.columns where table_schema='orka' order by 1, 2",
    ),
    constraints: await rows(
      "select conrelid::regclass::text as relation, conname, pg_get_constraintdef(oid) as definition from pg_constraint where connamespace='orka'::regnamespace order by 1, 2",
    ),
    indexes: await rows(
      "select indexname, indexdef from pg_indexes where schemaname='orka' order by 1",
    ),
    functions: await rows(
      "select proname, pg_get_functiondef(oid) as definition from pg_proc where pronamespace='orka'::regnamespace order by 1, 2",
    ),
    triggers: await rows(
      "select tgname, pg_get_triggerdef(oid) as definition from pg_trigger where not tgisinternal and tgrelid in (select oid from pg_class where relnamespace='orka'::regnamespace) order by 1, 2",
    ),
  };
}

// Servers built from public source 8ae9f97 or earlier applied these files and
// recorded 020_unscored_memory_holds.sql under its own number, 010.
async function installPublicSource(pool: Pool) {
  await pool.query(
    "create schema orka; create table orka.schema_migrations(name text primary key)",
  );
  for (const name of [
    ...expectedMigrations.slice(0, 9),
    "020_unscored_memory_holds.sql",
    "015_source_remote_key.sql",
    "027_source_merge.sql",
    "029_inbox.sql",
    "030_inbox_message_metadata.sql",
    "031_inbox_replies.sql",
    "032_inbox_source_agent.sql",
    "033_inbox_agent_identity.sql",
    "035_feedback.sql",
  ]) {
    const sql = await readFile(
      new URL(`../packages/server-core/migrations/${name}`, import.meta.url),
      "utf8",
    );
    await pool.query(sql);
    await pool.query("insert into orka.schema_migrations values($1)", [
      name === "020_unscored_memory_holds.sql"
        ? "010_unscored_memory_holds.sql"
        : name,
    ]);
  }
}

await test("a fresh server installs the baseline and GitHub migration atomically across concurrent restarts", async () => {
  assert.deepEqual(
    (
      await readdir(
        new URL("../packages/server-core/migrations/", import.meta.url),
      )
    ).filter((name) => name.endsWith(".sql")),
    expectedMigrations,
  );
  await database(async (pool) => {
    await Promise.all([migrate(pool), migrate(pool)]);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.equal(
      (
        await pool.query(
          "select count(*) from pg_tables where schemaname='orka'",
        )
      ).rows[0].count,
      "82",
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
    assert.deepEqual(await ledger(pool), expectedMigrations);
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
      source = randomUUID(),
      existingUser = randomUUID();
    const existingProfile = await pool.query(
      "insert into orka.env_profiles(user_id,label) values($1,'Existing member') returning xmin::text as version",
      [existingUser],
    );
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
    const legacyMac = randomUUID();
    await pool.query(
      "insert into orka.devices(id,owner,name) values($1,$2,$3)",
      [legacyMac, legacyUser, "Pre-upgrade workstation"],
    );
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
    assert.deepEqual(
      (
        await pool.query(
          "select xmin::text as version, welcome_email_sent_at is not null as welcomed from orka.env_profiles where user_id=$1",
          [existingUser],
        )
      ).rows,
      [{ version: existingProfile.rows[0].version, welcomed: true }],
      "migration 017 must suppress old profiles without updating each live row",
    );
    assert.deepEqual(
      (
        await pool.query(
          "select name,private_name from orka.devices where id=$1",
          [legacyMac],
        )
      ).rows,
      [{ name: "Mac", private_name: "Pre-upgrade workstation" }],
    );
    assert.deepEqual(await ledger(pool), expectedMigrations);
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
          "select id,name from orka.project_sources where project_id=$1",
          [project],
        )
      ).rows,
      [{ id: source, name: "Existing source" }],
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
    assert.deepEqual(await ledger(pool), expectedMigrations);
  });
});

await test("adding inbox details and replies preserves handoffs and claim recovery across upgrade", async () => {
  await database(async (pool) => {
    await installBefore(pool, "030_inbox_message_metadata.sql");
    const project = randomUUID();
    const claimant = randomUUID();
    const message = randomUUID();
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Team',$2)",
      [project, randomUUID()],
    );
    await pool.query(
      "insert into orka.members(project_id,user_id,role) values($1,$2,'member')",
      [project, claimant],
    );
    await pool.query(
      `insert into orka.inbox_messages(id,request_id,author_id,project_id,title,body,status,claimed_by,revision)
        values($1,$2,$3,$4,'Existing message','Keep this handoff.','claimed',$5,2)`,
      [message, randomUUID(), randomUUID(), project, claimant],
    );
    await migrate(pool);
    await checkManagedMigrations(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.deepEqual(
      (
        await pool.query(
          "select body,status,claimed_by,revision::int,author_label,metadata,reply_count::int,last_reply_at from orka.inbox_messages where id=$1",
          [message],
        )
      ).rows,
      [
        {
          body: "Keep this handoff.",
          status: "claimed",
          claimed_by: claimant,
          revision: 2,
          author_label: null,
          metadata: {},
          reply_count: 0,
          last_reply_at: null,
        },
      ],
    );
    await pool.query(
      "delete from orka.members where project_id=$1 and user_id=$2",
      [project, claimant],
    );
    assert.deepEqual(
      (
        await pool.query(
          "select status,claimed_by,revision::int from orka.inbox_messages where id=$1",
          [message],
        )
      ).rows,
      [{ status: "open", claimed_by: null, revision: 3 }],
    );
  });
});

await test("inbox attribution migration preserves both sides of existing threads without backfill", async () => {
  await database(async (pool) => {
    await installBefore(pool, "032_inbox_source_agent.sql");
    const [message, reply, owner] = [randomUUID(), randomUUID(), randomUUID()];
    await pool.query(
      `insert into orka.inbox_messages (id,request_id,author_id,title,body,metadata)
       values ($1,$2,$3,'Existing thread','Original body','{"sourceAgent":"codex"}')`,
      [message, randomUUID(), owner],
    );
    await pool.query(
      `insert into orka.inbox_replies (id,message_id,request_id,author_id,body)
       values ($1,$2,$3,$4,'Existing reply')`,
      [reply, message, randomUUID(), owner],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    const read = () =>
      pool.query(
        `select i.body,i.metadata,i.source_agent as agent,r.body as reply,r.source_agent as "replyAgent"
       from orka.inbox_messages i join orka.inbox_replies r on r.message_id=i.id
       where i.id=$1 and r.id=$2`,
        [message, reply],
      );
    assert.deepEqual((await read()).rows, [
      {
        body: "Original body",
        metadata: { sourceAgent: "codex" },
        agent: null,
        reply: "Existing reply",
        replyAgent: null,
      },
    ]);
    await assert.rejects(
      pool.query(
        "update orka.inbox_messages set source_agent='invalid agent' where id=$1",
        [message],
      ),
      { code: "23514" },
    );
    await assert.rejects(
      pool.query(
        "update orka.inbox_replies set source_agent='invalid agent' where id=$1",
        [reply],
      ),
      { code: "23514" },
    );
  });
});

await test("extending inbox agent identity preserves existing labels and their unknown origin", async () => {
  await database(async (pool) => {
    await installBefore(pool, "033_inbox_agent_identity.sql");
    const [message, reply, owner] = [randomUUID(), randomUUID(), randomUUID()];
    await pool.query(
      `insert into orka.inbox_messages (id,request_id,author_id,title,body,source_agent)
       values ($1,$2,$3,'Existing thread','Original body','codex')`,
      [message, randomUUID(), owner],
    );
    await pool.query(
      `insert into orka.inbox_replies (id,message_id,request_id,author_id,body,source_agent)
       values ($1,$2,$3,$4,'Existing reply','claude')`,
      [reply, message, randomUUID(), owner],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    const identities = () =>
      pool.query(
        `
      select source_agent as legacy,coalesce(source_agent_identity,source_agent) as source,
        source_agent_from_connection as detected from orka.inbox_messages where id=$1
      union all
      select source_agent,coalesce(source_agent_identity,source_agent),source_agent_from_connection
        from orka.inbox_replies where id=$2`,
        [message, reply],
      );
    assert.deepEqual((await identities()).rows, [
      { legacy: "codex", source: "codex", detected: false },
      { legacy: "claude", source: "claude", detected: false },
    ]);
    await pool.query(
      "update orka.inbox_messages set source_agent=null,source_agent_identity='grok',source_agent_from_connection=true where id=$1",
      [message],
    );
    await pool.query(
      "update orka.inbox_replies set source_agent=null,source_agent_identity='build-bot' where id=$1",
      [reply],
    );
    assert.deepEqual((await identities()).rows, [
      { legacy: null, source: "grok", detected: true },
      { legacy: null, source: "build-bot", detected: false },
    ]);
    await assert.rejects(
      pool.query(
        "update orka.inbox_messages set source_agent_identity=null where id=$1",
        [message],
      ),
      { code: "23514" },
    );
  });
});

await test("agent assignments survive the migration and clear on a legacy reopen", async () => {
  await database(async (pool) => {
    await installBefore(pool, "034_inbox_agent_assignments.sql");
    const [message, owner, agent] = [randomUUID(), randomUUID(), randomUUID()];
    await pool.query(
      `insert into orka.inbox_messages (id,request_id,author_id,title,body,source_agent)
       values ($1,$2,$3,'Existing handoff','Original body','codex')`,
      [message, randomUUID(), owner],
    );
    await migrate(pool);
    const read = () =>
      pool.query(
        `select status,author_id,source_agent,assigned_agent_id,assigned_agent_name
       from orka.inbox_messages where id=$1`,
        [message],
      );
    const original = {
      status: "open",
      author_id: owner,
      source_agent: "codex",
      assigned_agent_id: null,
      assigned_agent_name: null,
    };
    assert.deepEqual((await read()).rows, [original]);
    await pool.query(
      `update orka.inbox_messages set status='claimed',claimed_by=$2,
       assigned_agent_id=$3,assigned_agent_name='Grok Bot',revision=revision+1 where id=$1`,
      [message, owner, agent],
    );
    assert.deepEqual((await read()).rows, [
      {
        ...original,
        status: "claimed",
        assigned_agent_id: agent,
        assigned_agent_name: "Grok Bot",
      },
    ]);
    await pool.query(
      `update orka.inbox_messages set status='open',claimed_by=null,revision=revision+1 where id=$1`,
      [message],
    );
    assert.deepEqual((await read()).rows, [original]);
    assert.deepEqual(await ledger(pool), expectedMigrations);
  });
});

await test("OpenCode and Antigravity sources are stored after the upgrade without changing existing rows", async () => {
  await database(async (pool) => {
    await installBefore(pool, "038_snapshot_source_checks.sql");
    const [project, owner] = [randomUUID(), randomUUID()];
    const hash = "c".repeat(64);
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Existing project',$2)",
      [project, owner],
    );
    await pool.query("insert into orka.blobs values($1,$2,12)", [
      project,
      hash,
    ]);
    const handoff = (source: string) =>
      pool.query(
        `insert into orka.handoffs
         (id,created_by,request_id,token_hash,title,source,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,expires_at)
         values ($1,$2,$3,$4,'Existing handoff',$5,0,1,0,$6,1,now()+interval '7 days')`,
        [
          randomUUID(),
          owner,
          randomUUID(),
          randomUUID().replaceAll("-", "").repeat(2),
          source,
          hash,
        ],
      );
    const intent = (provider: string) =>
      pool.query(
        `insert into orka.team_session_blob_intents
         (project_id,author,request_id,device_id,resource_id,provider,title,hash,requires_global_opt_in)
         values ($1,$2,$3,$4,$5,$6,'Existing session',$7,false)`,
        [
          project,
          owner,
          randomUUID(),
          randomUUID(),
          randomUUID(),
          provider,
          hash,
        ],
      );
    const stored = async () =>
      (
        await pool.query(
          `select 'handoff' as kind,source from orka.handoffs
           union all select 'intent',provider from orka.team_session_blob_intents order by 1,2`,
        )
      ).rows.map((row) => `${row.kind}:${row.source}`);
    for (const source of ["claude", "codex", "pi"]) {
      await handoff(source);
      await intent(source);
    }
    await assert.rejects(handoff("opencode"), { code: "23514" });
    await assert.rejects(intent("antigravity"), { code: "23514" });
    const existing = await stored();
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.deepEqual(await stored(), existing);
    for (const source of ["opencode", "antigravity"]) {
      await handoff(source);
      await intent(source);
    }
    await assert.rejects(handoff("manual"), { code: "23514" });
    await assert.rejects(intent("manual"), { code: "23514" });
  });
});

await test("private items saved before projects stay with their author and gain no project", async () => {
  await database(async (pool) => {
    await installBefore(pool, "039_private_item_projects.sql");
    const [owner, item, project] = [randomUUID(), randomUUID(), randomUUID()];
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Existing project',$2)",
      [project, owner],
    );
    await pool.query(
      `insert into orka.private_cloud_items(owner_id,id,revision,kind,title,encoding,content,content_bytes,content_hash)
       values($1,$2,1,'plan','Existing plan','gzip-v1','\\x00',1,$3)`,
      [owner, item, "a".repeat(64)],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    const read = async () =>
      (
        await pool.query(
          `select i.title,i.revision,i.project_id as project,
             (select private_saving from orka.projects where id=$2) as saving
           from orka.private_cloud_items i where i.owner_id=$1 and i.id=$3`,
          [owner, project, item],
        )
      ).rows;
    assert.deepEqual(await read(), [
      { title: "Existing plan", revision: "1", project: null, saving: true },
    ]);
    // A purged project clears the link. The item is its author's to keep.
    await pool.query(
      "update orka.private_cloud_items set project_id=$1 where id=$2",
      [project, item],
    );
    await pool.query("delete from orka.projects where id=$1", [project]);
    assert.deepEqual(await read(), [
      { title: "Existing plan", revision: "1", project: null, saving: null },
    ]);
    await assert.rejects(
      pool.query(
        "update orka.private_cloud_items set project_id=$1 where id=$2",
        [randomUUID(), item],
      ),
      { code: "23503" },
    );
  });
});

await test("projects that predate knowledge roles keep their rules until their Owner converts them", async () => {
  await database(async (pool) => {
    await installBefore(pool, "042_knowledge_roles.sql");
    const [owner, member, project] = [randomUUID(), randomUUID(), randomUUID()];
    await pool.query(
      "insert into orka.projects(id,name,created_by,governed,role_policies) values($1,'Existing project',$2,true,$3)",
      [project, owner, { admin: {}, member: {} }],
    );
    await pool.query(
      "insert into orka.members values($1,$2,'owner'),($1,$3,'member')",
      [project, owner, member],
    );
    await pool.query(
      "insert into orka.invites(token_hash,project_id,expires_at) values($1,$2,now()+interval '1 day')",
      ["a".repeat(64), project],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    const read = async () => ({
      project: (
        await pool.query(
          "select knowledge_roles,role_policies is not null as policies from orka.projects where id=$1",
          [project],
        )
      ).rows,
      seats: (
        await pool.query(
          "select role,knowledge_role from orka.members where project_id=$1 order by role",
          [project],
        )
      ).rows,
      invites: (
        await pool.query(
          "select knowledge_role from orka.invites where project_id=$1",
          [project],
        )
      ).rows,
    });
    assert.deepEqual(await read(), {
      project: [{ knowledge_roles: false, policies: true }],
      seats: [
        { role: "member", knowledge_role: null },
        { role: "owner", knowledge_role: null },
      ],
      invites: [{ knowledge_role: null }],
    });
    // An older release still adds seats without naming the new column.
    await pool.query("insert into orka.members values($1,$2,'member')", [
      project,
      randomUUID(),
    ]);
    await assert.rejects(
      pool.query("update orka.members set knowledge_role='admin'"),
      { code: "23514" },
    );
    await assert.rejects(
      pool.query("update orka.invites set knowledge_role='editor'"),
      { code: "23514" },
    );
    const conversion = [project, owner, "{}", "[]"];
    await pool.query(
      "insert into orka.knowledge_role_conversions(project_id,author,previous,roles) values($1,$2,$3,$4)",
      conversion,
    );
    await assert.rejects(
      pool.query(
        "insert into orka.knowledge_role_conversions(project_id,author,previous,roles) values($1,$2,$3,$4)",
        conversion,
      ),
      { code: "23505" },
    );
    await pool.query("delete from orka.projects where id=$1", [project]);
    assert.equal(
      (await pool.query("select count(*) from orka.knowledge_role_conversions"))
        .rows[0].count,
      "0",
    );
  });
});

await test("CLI sign-ins belong to an existing Hosted MCP connection and leave with it", async () => {
  await database(async (pool) => {
    await installBefore(pool, "041_cli_credentials.sql");
    const [user, client, connection, credential] = [
      randomUUID(),
      randomUUID(),
      randomUUID(),
      randomUUID(),
    ];
    await pool.query(
      "insert into orka.hosted_mcp_clients(id,registration_hash,name,redirect_uris) values($1,$2,'Existing client','{}')",
      [client, "c".repeat(64)],
    );
    await pool.query(
      `insert into orka.hosted_mcp_connections(id,user_id,client_id,redirect_uri,project_ids,data_types,personal_cloud,
         access_hash,refresh_hash,access_expires_at,expires_at)
       values($1,$2,$3,'https://client.example.test/callback','{}','{context}',false,$4,$5,now(),now()+interval '30 days')`,
      [connection, user, client, "a".repeat(64), "b".repeat(64)],
    );
    // Before 041, a device named Linux had its name moved like any other.
    await pool.query(
      "insert into orka.devices(id,owner,name) values($1,$2,'Linux')",
      [randomUUID(), randomUUID()],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    // Linux and Windows are the public names of thencee devices. Any other
    // name still moves to the owner-only field.
    await pool.query(
      "insert into orka.devices(id,owner,name) values($1,$4,'Linux'),($2,$4,'Windows'),($3,$4,'Work laptop')",
      [randomUUID(), randomUUID(), randomUUID(), user],
    );
    assert.deepEqual(
      (
        await pool.query(
          "select name,private_name from orka.devices where owner=$1 order by name",
          [user],
        )
      ).rows,
      [
        { name: "Linux", private_name: null },
        { name: "Mac", private_name: "Work laptop" },
        { name: "Windows", private_name: null },
      ],
    );
    await pool.query(
      `insert into orka.cli_tickets(ticket_hash,connection_id,user_id,write,expires_at,consumed_at,credential_id)
       values($1,$2,$3,false,now()+interval '10 minutes',now(),$4)`,
      ["d".repeat(64), connection, user, credential],
    );
    await pool.query(
      `insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,platform,expires_at)
       values($1,$2,$3,$4,false,'linux',now()+interval '30 days')`,
      [credential, connection, user, "e".repeat(64)],
    );
    await assert.rejects(
      pool.query(
        `insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,expires_at)
         values($1,$2,$3,$4,false,now())`,
        [randomUUID(), connection, user, "e".repeat(64)],
      ),
      { code: "23505" },
    );
    await assert.rejects(
      pool.query(
        `insert into orka.cli_credentials(id,connection_id,user_id,token_hash,write,label,expires_at)
         values($1,$2,$3,$4,false,$5,now())`,
        [randomUUID(), connection, user, "f".repeat(64), "x".repeat(65)],
      ),
      { code: "23514" },
    );
    // Running 041 again keeps the sign-ins and moves no name. The trigger
    // still applies on a rename, and a name moved before 041 stays private.
    await pool.query(
      await readFile(
        new URL(
          "../packages/server-core/migrations/041_cli_credentials.sql",
          import.meta.url,
        ),
        "utf8",
      ),
    );
    await pool.query(
      "update orka.devices set name=case name when 'Linux' then 'Windows' else 'Home desktop' end where owner=$1 and name<>'Mac'",
      [user],
    );
    assert.deepEqual(
      (
        await pool.query(
          "select name,private_name from orka.devices order by name,private_name",
        )
      ).rows,
      [
        { name: "Mac", private_name: "Home desktop" },
        { name: "Mac", private_name: "Linux" },
        { name: "Mac", private_name: "Work laptop" },
        { name: "Windows", private_name: null },
      ],
    );
    assert.deepEqual(
      (
        await pool.query(
          "select k.platform,t.credential_id from orka.cli_credentials k join orka.cli_tickets t on t.credential_id=k.id",
        )
      ).rows,
      [{ platform: "linux", credential_id: credential }],
    );
    await pool.query("delete from orka.hosted_mcp_connections where id=$1", [
      connection,
    ]);
    const counts = await pool.query(
      "select (select count(*) from orka.cli_tickets) as tickets,(select count(*) from orka.cli_credentials) as credentials",
    );
    assert.deepEqual(counts.rows, [{ tickets: "0", credentials: "0" }]);
  });
});

await test("sync requests belong to a device and leave with it, and thencee devices are marked", async () => {
  await database(async (pool) => {
    await installBefore(pool, "043_sync_requests.sql");
    const owner = randomUUID();
    const [mac, linux, windows] = [randomUUID(), randomUUID(), randomUUID()];
    await pool.query(
      "insert into orka.devices(id,owner,name) values($1,$4,'Mac'),($2,$4,'Linux'),($3,$4,'Windows')",
      [mac, linux, windows, owner],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    // Only thencee registers Linux and Windows devices. Earlier Macs are desktops.
    assert.deepEqual(
      (
        await pool.query(
          "select name,kind,heartbeat_at,executor_version,last_run from orka.devices where owner=$1 order by name",
          [owner],
        )
      ).rows,
      [
        {
          name: "Linux",
          kind: "thencee",
          heartbeat_at: null,
          executor_version: null,
          last_run: null,
        },
        {
          name: "Mac",
          kind: "desktop",
          heartbeat_at: null,
          executor_version: null,
          last_run: null,
        },
        {
          name: "Windows",
          kind: "thencee",
          heartbeat_at: null,
          executor_version: null,
          last_run: null,
        },
      ],
    );
    // An older release still registers devices without naming the new columns.
    await pool.query(
      "insert into orka.devices(id,owner,name) values($1,$2,'Mac')",
      [randomUUID(), owner],
    );
    await assert.rejects(
      pool.query("update orka.devices set kind='phone' where id=$1", [mac]),
      { code: "23514" },
    );
    await assert.rejects(
      pool.query("update orka.devices set executor_version=$2 where id=$1", [
        mac,
        "x".repeat(65),
      ]),
      { code: "23514" },
    );
    const request = (
      await pool.query(
        `insert into orka.sync_requests(user_id,device_id,project_ids,expires_at)
         values($1,$2,$3,now()+interval '10 minutes') returning id,full_sync,outcome`,
        [owner, mac, [randomUUID()]],
      )
    ).rows[0];
    assert.equal(request.full_sync, false);
    assert.equal(request.outcome, null);
    await pool.query(
      "update orka.sync_requests set outcome='timed_out' where id=$1",
      [request.id],
    );
    await assert.rejects(
      pool.query("update orka.sync_requests set outcome='done' where id=$1", [
        request.id,
      ]),
      { code: "23514" },
    );
    await assert.rejects(
      pool.query(
        "insert into orka.sync_requests(user_id,device_id,project_ids,expires_at) values($1,$2,'{}',now())",
        [owner, randomUUID()],
      ),
      { code: "23503" },
    );
    await pool.query("delete from orka.devices where id=$1", [mac]);
    assert.equal(
      (await pool.query("select count(*) from orka.sync_requests")).rows[0]
        .count,
      "0",
    );
  });
});

await test("shared resource retention leaves existing accepted content and tombstones intact on upgrade", async () => {
  await database(async (pool) => {
    await installBefore(pool, "044_resource_retention.sql");
    const [project, owner, liveId, deletedId] = Array.from({ length: 4 }, () =>
      randomUUID(),
    );
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Existing project',$2)",
      [project, owner],
    );
    const live = {
      resourceId: liveId,
      title: "Existing skill",
      deleted: false,
    };
    const deleted = {
      resourceId: deletedId,
      title: "Earlier deletion",
      deleted: true,
    };
    await pool.query(
      "insert into orka.resources values($1,$2,1,$3),($1,$4,2,$5)",
      [project, liveId, live, deletedId, deleted],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.deepEqual(
      (
        await pool.query(
          "select payload,erased_from_revision from orka.resources where project_id=$1 order by revision",
          [project],
        )
      ).rows,
      [
        { payload: live, erased_from_revision: null },
        { payload: deleted, erased_from_revision: null },
      ],
    );
    assert.equal(
      (
        await pool.query(
          "select 1 from orka.deleted_resources where project_id=$1",
          [project],
        )
      ).rowCount,
      0,
    );
  });
});

await test("existing accounts get capture defaults without a notice, and running the migration again keeps their choices", async () => {
  await database(async (pool) => {
    await installBefore(pool, "045_capture_preferences.sql");
    const owner = randomUUID();
    await pool.query(
      "insert into orka.cloud_session_preferences(owner_id,include_tool_calls,private_mcp_read) values($1,true,false)",
      [owner],
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    const read = async () =>
      (
        await pool.query(
          `select include_tool_calls,private_mcp_read,capture_items,capture_kinds,capture_notice_at
           from orka.cloud_session_preferences where owner_id=$1`,
          [owner],
        )
      ).rows[0];
    // Capture waits for the notice, so the defaults start nothing.
    assert.deepEqual(await read(), {
      include_tool_calls: true,
      private_mcp_read: false,
      capture_items: true,
      capture_kinds: ["session", "skill", "memory"],
      capture_notice_at: null,
    });
    await pool.query(
      "update orka.cloud_session_preferences set capture_items=false,capture_kinds='{memory}',capture_notice_at=now() where owner_id=$1",
      [owner],
    );
    await pool.query(
      await readFile(
        new URL(
          "../packages/server-core/migrations/045_capture_preferences.sql",
          import.meta.url,
        ),
        "utf8",
      ),
    );
    const again = await read();
    assert.equal(again.capture_items, false);
    assert.deepEqual(again.capture_kinds, ["memory"]);
    assert.ok(again.capture_notice_at instanceof Date);
    await assert.rejects(
      pool.query(
        "update orka.cloud_session_preferences set capture_kinds='{memory,plan}' where owner_id=$1",
        [owner],
      ),
      { code: "23514" },
    );
  });
});

await test("receipts start empty, and blobs stored earlier are scanned when a push first uses them", async () => {
  await database(async (pool) => {
    await installBefore(pool, "046_intake.sql");
    const [project, owner] = [randomUUID(), randomUUID()];
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Team',$2)",
      [project, owner],
    );
    await pool.query("insert into orka.blobs values($1,'a',1)", [project]);
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    // An older release still stores blobs without naming the new column.
    await pool.query("insert into orka.blobs values($1,'b',1)", [project]);
    assert.deepEqual(
      (
        await pool.query(
          "select hash,secret_kind from orka.blobs where project_id=$1 order by hash",
          [project],
        )
      ).rows,
      [
        { hash: "a", secret_kind: null },
        { hash: "b", secret_kind: null },
      ],
    );
    assert.deepEqual(
      (await pool.query("select count(*)::int as n from orka.intake")).rows,
      [{ n: 0 }],
    );
    // A receipt holds only the outcomes and senders this release records.
    for (const [via, status] of [
      ["revert", "kept"],
      ["device", "queued"],
    ])
      await assert.rejects(
        pool.query(
          `insert into orka.intake(author,request_id,audience,resource_id,kind,request_hash,via_kind,status)
           values($1,$2,'team',$2,'memory','hash',$3,$4)`,
          [owner, randomUUID(), via, status],
        ),
        { code: "23514" },
      );
  });
});
await test("dashboard metrics access migration preserves grants and permits metrics-only rows", async () => {
  await database(async (pool) => {
    await installBefore(pool, "050_dashboard_metrics_access.sql");
    await pool.query(
      "insert into orka.dashboard_access_grants(email,releases,health,manage) values('existing@example.test','view','none','none')",
    );
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.deepEqual(
      (
        await pool.query(
          "select email,releases,health,manage,metrics from orka.dashboard_access_grants where email='existing@example.test'",
        )
      ).rows,
      [
        {
          email: "existing@example.test",
          releases: "view",
          health: "none",
          manage: "none",
          metrics: "none",
        },
      ],
    );
    await pool.query(
      "insert into orka.dashboard_access_grants(email,releases,health,manage,metrics) values('metrics-only@example.test','none','none','none','view')",
    );
    await assert.rejects(
      pool.query(
        "insert into orka.dashboard_access_grants(email,releases,health,manage,metrics) values('invalid-level@example.test','none','none','none','manage')",
      ),
      { code: "23514" },
    );
    await assert.rejects(
      pool.query(
        "insert into orka.dashboard_access_grants(email,releases,health,manage,metrics) values('empty@example.test','none','none','none','none')",
      ),
      { code: "23514" },
    );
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
    await pool.query(`
      insert into orka.desktop_update_releases(version,staged_revision,notes,sha256,manifest,status)
        values ('1.2.3',1,'Test release','fixture','{}','draft');
      update orka.desktop_update_control set revision=1,current_version='1.2.3';
    `);
    const handoff = randomUUID();
    await pool.query(
      `insert into orka.handoffs(id,created_by,request_id,token_hash,title,source,memory_count,message_count,tool_call_count,payload_hash,payload_bytes,expires_at,revoked_at,blobs_cleaned_at)
        values ($1,$2,$3,repeat('a',64),'Revoked handoff','pi',0,1,0,repeat('b',64),1,now(),now(),now())`,
      [handoff, randomUUID(), randomUUID()],
    );
    const inboxMessage = randomUUID();
    await pool.query(
      `insert into orka.inbox_messages(id,request_id,author_id,project_id,title,body,author_label,metadata)
        values($1,$2,$3,$4,'Saved item','Keep this handoff.','Release helper',$5)`,
      [
        inboxMessage,
        randomUUID(),
        randomUUID(),
        project,
        { repositoryName: "releases" },
      ],
    );
    const feedbackId = randomUUID();
    await pool.query(
      `insert into orka.product_feedback(id,user_id,client,category,text)
        values($1,$2,'unknown','bug','Keep this product report.')`,
      [feedbackId, randomUUID()],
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
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.equal(
      (
        await pool.query("select text from orka.product_feedback where id=$1", [
          feedbackId,
        ])
      ).rows[0].text,
      "Keep this product report.",
    );
    assert.deepEqual(
      (
        await pool.query(`select c.revision::int, r.version, r.status
          from orka.desktop_update_control c
          join orka.desktop_update_releases r on r.version=c.current_version`)
      ).rows,
      [{ revision: 1, version: "1.2.3", status: "draft" }],
    );
    assert.equal(
      (
        await pool.query("select name from orka.projects where id=$1", [
          project,
        ])
      ).rows[0].name,
      "Historical project",
    );
    assert.deepEqual(
      (
        await pool.query(
          "select title,blobs_cleaned_at is not null as cleaned from orka.handoffs where id=$1",
          [handoff],
        )
      ).rows,
      [{ title: "Revoked handoff", cleaned: true }],
    );
    assert.deepEqual(
      (
        await pool.query(
          "select title,body,author_label,metadata from orka.inbox_messages where id=$1",
          [inboxMessage],
        )
      ).rows,
      [
        {
          title: "Saved item",
          body: "Keep this handoff.",
          author_label: "Release helper",
          metadata: { repositoryName: "releases" },
        },
      ],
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

await test("a server installed from the earlier public source upgrades in place", async () => {
  let fresh: Awaited<ReturnType<typeof schemaOf>> | undefined;
  await database(async (pool) => {
    await migrate(pool);
    fresh = await schemaOf(pool);
  });
  await database(async (pool) => {
    await installPublicSource(pool);
    const project = randomUUID();
    await pool.query(
      "insert into orka.projects(id,name,created_by) values($1,'Keep this project',$2)",
      [project, randomUUID()],
    );
    // A second run must leave the same ledger and schema.
    for (let run = 0; run < 2; run++) {
      await migrate(pool);
      assert.deepEqual(await ledger(pool), expectedMigrations);
      assert.deepEqual(await schemaOf(pool), fresh);
    }
    assert.equal(
      (
        await pool.query("select name from orka.projects where id=$1", [
          project,
        ])
      ).rows[0].name,
      "Keep this project",
    );
  });
});

await test("a ledger with both names for the unscored holds migration keeps the current one", async () => {
  await database(async (pool) => {
    await installPublicSource(pool);
    await pool.query("insert into orka.schema_migrations values($1)", [
      "020_unscored_memory_holds.sql",
    ]);
    await migrate(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
  });
});

await test("managed startup waits for the migration job, and rollback accepts an additive suffix", async () => {
  await database(async (pool) => {
    const incompatible = { code: "ORKA_MANAGED_MIGRATIONS_REQUIRED" };
    await assert.rejects(checkManagedMigrations(pool), incompatible);
    assert.equal(
      (await pool.query("select to_regnamespace('orka') as schema")).rows[0]
        .schema,
      null,
    );

    await migrate(pool, { managed: true });
    await checkManagedMigrations(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);

    const nextNumber = String(expectedMigrations.length + 1).padStart(3, "0");
    const future = `${nextNumber}_additive_fixture.sql`;
    await pool.query("create table orka.future_feature(id uuid primary key)");
    await pool.query("insert into orka.schema_migrations values($1)", [future]);
    await checkManagedMigrations(pool);
    await migrate(pool, { managed: true });
    assert.deepEqual(await ledger(pool), [...expectedMigrations, future]);
    await assert.rejects(migrate(pool), LegacySchemaError);

    // A second branch at the same migration number is not a newer suffix.
    await pool.query("insert into orka.schema_migrations values($1)", [
      `${nextNumber}_another_branch.sql`,
    ]);
    await assert.rejects(checkManagedMigrations(pool), incompatible);
    await assert.rejects(migrate(pool, { managed: true }), incompatible);
    await pool.query("delete from orka.schema_migrations where name like $1", [
      "%_another_branch.sql",
    ]);

    // A newer migration cannot stand in for a missing known migration.
    await pool.query("delete from orka.schema_migrations where name=$1", [
      expectedMigrations.at(-1),
    ]);
    await assert.rejects(checkManagedMigrations(pool), incompatible);
    await assert.rejects(migrate(pool, { managed: true }), incompatible);
    assert.deepEqual(await ledger(pool), [
      ...expectedMigrations.slice(0, -1),
      future,
    ]);
  });
});

await test("the managed migration job aborts when DDL contends with a live reader", async () => {
  await database(async (pool) => {
    // Stop just before the migration that rewrites desktop_update_control, so
    // later additive migrations do not change what this contention case covers.
    const previousMigrations = expectedMigrations.slice(
      0,
      expectedMigrations.indexOf("013_desktop_update_recent_testers.sql"),
    );
    await pool.query(
      "create schema orka; create table orka.schema_migrations(name text primary key)",
    );
    for (const name of previousMigrations) {
      const file = new URL(
        `../packages/server-core/migrations/${name}`,
        import.meta.url,
      );
      await pool.query(await readFile(file, "utf8"));
      await pool.query("insert into orka.schema_migrations values($1)", [name]);
    }
    await pool.query(
      `insert into orka.desktop_update_releases
         (version, staged_revision, notes, sha256, manifest, status, allowlist)
       values ('1.2.3', 1, 'Earlier release', 'fixture', '{}', 'public',
               '{old@example.test,shared@example.test}'),
              ('1.2.4', 2, 'Later release', 'fixture', '{}', 'early',
               '{z@example.test,shared@example.test,a@example.test}'),
              ('1.2.5', 3, 'Without audit', 'fixture', '{}', 'draft',
               '{unaudited@example.test}')`,
    );
    await pool.query(
      `insert into orka.desktop_update_audit(revision, version, action, actor_id)
       values (4, '1.2.3', 'allowlist', $1),
              (5, '1.2.4', 'allowlist', $1),
              (6, '1.2.3', 'public', $1)`,
      [randomUUID()],
    );
    const reader = await pool.connect();
    try {
      await reader.query("begin");
      await reader.query(
        "lock table orka.desktop_update_control in access share mode",
      );
      await assert.rejects(migrate(pool, { managed: true }), { code: "55P03" });
      assert.deepEqual(await ledger(pool), previousMigrations);
      await reader.query("select revision from orka.desktop_update_control");
    } finally {
      await reader.query("rollback");
      reader.release();
    }
    await migrate(pool, { managed: true });
    await checkManagedMigrations(pool);
    assert.deepEqual(await ledger(pool), expectedMigrations);
    assert.deepEqual(
      (
        await pool.query(
          "select recent_testers from orka.desktop_update_control where singleton",
        )
      ).rows[0].recent_testers,
      [
        "a@example.test",
        "shared@example.test",
        "z@example.test",
        "old@example.test",
        "unaudited@example.test",
      ],
    );
  });
});
