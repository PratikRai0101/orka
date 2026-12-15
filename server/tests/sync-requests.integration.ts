import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import {
  syncHeartbeatResponse,
  syncRun,
  type SyncHeartbeatRequest,
} from "@portable/protocol";
import { Store } from "./bridge/store.js";
import { Blobs } from "./fixtures/blobs.js";
import { createApi } from "./bridge/main.js";
import { acceptingMemoryResolver } from "./fixtures/memory-fixtures.js";

async function fixture() {
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const home = await mkdtemp(join(tmpdir(), "orka-sync-requests-"));
  const owner = randomUUID(),
    outsider = randomUUID();
  const blobs = new Blobs(home);
  const store = new Store(pool, blobs, acceptingMemoryResolver());
  const server = createApi(store, async (token) => token);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const url = `http://127.0.0.1:${address.port}`;
  const api = async (path: string, input?: unknown, user = owner) => {
    const response = await fetch(url + path, {
      method: input === undefined ? "GET" : "POST",
      headers: {
        Authorization: `Bearer ${user}`,
        "Content-Type": "application/json",
      },
      ...(input === undefined ? {} : { body: JSON.stringify(input) }),
      signal: AbortSignal.timeout(10000),
    });
    return { status: response.status, value: await response.json() };
  };
  return {
    pool,
    blobs,
    owner,
    outsider,
    store,
    api,
    close: async () => {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      await pool.query("delete from orka.projects where created_by=$1", [
        owner,
      ]);
      await pool.query("delete from orka.devices where owner=any($1::uuid[])", [
        [owner, outsider],
      ]);
      await pool.end();
      await rm(home, { recursive: true, force: true });
    },
  };
}

// A fake desktop heartbeats as the app's daemon does: it lists its projects
// with their cursors, syncs what it is told, and reports finished requests on
// its next heartbeat.
await test("a heartbeating device learns of changes, collects a sync request once and reports its outcome", async () => {
  const f = await fixture();
  try {
    assert.equal((await f.api("/v2/instance")).value.syncHeartbeat, 1);
    const project = await f.store.createProject(f.owner, "Sync requests");
    const device = randomUUID(),
      other = randomUUID();
    assert.equal(
      (
        await f.api("/v2/devices", {
          id: device,
          name: "Mac",
          privateName: "Studio",
        })
      ).status,
      200,
    );
    await f.store.device(f.owner, other, "Laptop");
    const beat = async (
      body: Omit<SyncHeartbeatRequest, "deviceId">,
      user = f.owner,
    ) => {
      const response = await f.api(
        "/v2/sync/heartbeat",
        { deviceId: device, ...body },
        user,
      );
      if (response.status === 200) syncHeartbeatResponse.parse(response.value);
      return response;
    };

    // A new device learns its projects from `joined`.
    assert.deepEqual((await beat({ projects: [] })).value, {
      changed: [],
      joined: [project],
      requests: [],
      nextHeartbeatSeconds: 60,
    });
    const outsider = await beat({ projects: [] }, f.outsider);
    assert.deepEqual(
      [outsider.status, outsider.value.error],
      [403, "Register this device first"],
    );

    // A change from the other device marks the project changed until this
    // device pulls past it.
    const listed = (cursor: number) => ({
      projects: [{ projectId: project, cursor, policyRevision: 0 }],
    });
    assert.deepEqual((await beat(listed(0))).value.changed, []);
    const bytes = Buffer.from("Prefer small pull requests.\n");
    const hash = await f.blobs.put(project, bytes);
    await f.pool.query("insert into orka.blobs values($1,$2,$3)", [
      project,
      hash,
      bytes.length,
    ]);
    await f.store.mutate(f.owner, {
      version: 2,
      id: randomUUID(),
      projectId: project,
      deviceId: other,
      baseRevision: 0,
      resource: {
        resourceId: randomUUID(),
        kind: "memory",
        source: "shared",
        logicalPath: "instructions/AGENTS.md",
        title: "Instructions",
        files: [
          { path: "content.md", hash, size: bytes.length, executable: false },
        ],
        deleted: false,
      },
    });
    assert.deepEqual((await beat(listed(0))).value.changed, [project]);
    const pulled = await f.api(
      `/v2/sync/pull?projectId=${project}&policyRevision=0`,
    );
    assert.equal(pulled.status, 200);
    assert.deepEqual((await beat(listed(pulled.value.cursor))).value, {
      changed: [],
      joined: [],
      requests: [],
      nextHeartbeatSeconds: 60,
    });

    // Hosted MCP's sync tool stores a request like this one.
    const request = randomUUID();
    await f.pool.query(
      `insert into orka.sync_requests(id,user_id,device_id,project_ids,expires_at)
       values($1,$2,$3,$4,now()+interval '10 minutes')`,
      [request, f.owner, device, [project]],
    );
    const collected = await beat(listed(pulled.value.cursor));
    assert.deepEqual(
      collected.value.requests.map(
        (r: { id: string; projectIds: string[]; full: boolean }) => [
          r.id,
          r.projectIds,
          r.full,
        ],
      ),
      [[request, [project], false]],
    );
    assert.deepEqual(
      (await beat(listed(pulled.value.cursor))).value.requests,
      [],
    );

    // The device reports the outcome and its last run on the next heartbeat.
    const lastRun = {
      finishedAt: "2026-12-10T10:00:30.000Z",
      outcome: "synced",
      trigger: "request",
      projects: 1,
      error: null,
    } as const;
    await beat({
      ...listed(pulled.value.cursor),
      appVersion: "0.3.36",
      completed: [{ requestId: request, outcome: "synced" }],
      lastRun,
    });
    assert.deepEqual(
      (
        await f.pool.query(
          "select outcome,completed_at is not null as completed from orka.sync_requests where id=$1",
          [request],
        )
      ).rows,
      [{ outcome: "synced", completed: true }],
    );
    assert.deepEqual(
      (
        await f.pool.query(
          "select executor_version,last_run,heartbeat_at is not null as alive from orka.devices where id=$1",
          [device],
        )
      ).rows,
      [{ executor_version: "0.3.36", last_run: lastRun, alive: true }],
    );

    // A run finished outside the heartbeat, such as a thencee sync, is reported.
    assert.deepEqual(
      (
        await f.api("/v2/sync/report", {
          deviceId: device,
          outcome: "failed",
          projects: [
            {
              projectId: project,
              written: 0,
              unchanged: 1,
              held: 0,
              failed: 1,
            },
          ],
          error: "The network is unavailable.",
        })
      ).value,
      { ok: true },
    );
    const { finishedAt, ...reported } = syncRun.parse(
      (
        await f.pool.query("select last_run from orka.devices where id=$1", [
          device,
        ])
      ).rows[0].last_run,
    );
    // The service stamps the run when the report arrives.
    assert.ok(Math.abs(Date.now() - Date.parse(finishedAt)) < 60000);
    assert.deepEqual(reported, {
      outcome: "failed",
      trigger: "manual",
      projects: 1,
      error: "The network is unavailable.",
    });
  } finally {
    await f.close();
  }
});
