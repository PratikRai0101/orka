import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { Pool } from "pg";
import { createApi } from "./bridge/main.js";
import { Store } from "./bridge/store.js";
import { Blobs } from "./fixtures/blobs.js";

await test("retired ENV routes leave historical ciphertext intact", async () => {
  const home = await mkdtemp(join(tmpdir(), "orka-retired-env-"));
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const store = new Store(pool, new Blobs(home));
  const owner = randomUUID();
  const server = createApi(store, async (token) => token);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const headers = {
    Authorization: `Bearer ${owner}`,
    "Content-Type": "application/json",
    "X-Orka-Governance": "1",
  };
  try {
    const projectId = await store.createProject(
      owner,
      "Retirement fixture",
      true,
    );
    const setId = randomUUID();
    const header = { manifest: { name: "Historical fixture", deleted: false } };
    const ciphertext = "synthetic-retained-ciphertext";
    await pool.query(
      "insert into orka.env_sets (project_id,id,revision,header,ciphertext) values ($1,$2,1,$3,$4)",
      [projectId, setId, header, ciphertext],
    );

    const capabilities = await fetch(`${origin}/v2/env/capabilities`, {
      headers,
    });
    assert.equal(capabilities.status, 404);
    await capabilities.arrayBuffer();
    const action = await fetch(`${origin}/v2/env/action`, {
      method: "POST",
      headers,
      body: JSON.stringify({}),
    });
    assert.equal(action.status, 404);
    await action.arrayBuffer();

    const catalog = await fetch(`${origin}/v2/governance/action`, {
      method: "POST",
      headers,
      body: JSON.stringify({ action: "catalog", input: { projectId } }),
    });
    assert.equal(catalog.status, 200);
    const result = await catalog.json();
    assert.equal(result.access.memory.mode, "publish");
    assert.equal(Object.hasOwn(result.access, "env"), false);
    assert.equal(Object.hasOwn(result, "envSets"), false);

    const retained = await pool.query(
      "select revision,header,ciphertext from orka.env_sets where project_id=$1 and id=$2",
      [projectId, setId],
    );
    assert.deepEqual(retained.rows, [{ revision: "1", header, ciphertext }]);
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    await store.close();
    await pool.end();
    await rm(home, { recursive: true, force: true });
  }
});
