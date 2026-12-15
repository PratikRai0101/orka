import test from "node:test";
import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import {
  credentialRefusal,
  intakeReceiptsResponse,
  syncHeartbeatResponse,
  type Change,
  type IntakeReceipt,
} from "@portable/protocol";
import { Store } from "./bridge/store.js";
import { Blobs } from "./fixtures/blobs.js";
import { createApi } from "./bridge/main.js";
import { acceptingMemoryResolver } from "./fixtures/memory-fixtures.js";

async function fixture() {
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const home = await mkdtemp(join(tmpdir(), "orka-intake-"));
  const owner = randomUUID();
  const store = new Store(pool, new Blobs(home), acceptingMemoryResolver());
  const server = createApi(store, async (token) => token);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const url = `http://127.0.0.1:${address.port}`;
  const send = async (method: string, path: string, body?: string) => {
    const response = await fetch(url + path, {
      method,
      headers: {
        Authorization: `Bearer ${owner}`,
        "Content-Type": "application/json",
      },
      ...(body === undefined ? {} : { body }),
      signal: AbortSignal.timeout(10000),
    });
    return { status: response.status, value: await response.json() };
  };
  return {
    pool,
    owner,
    store,
    get: (path: string) => send("GET", path),
    post: (path: string, input: unknown) =>
      send("POST", path, JSON.stringify(input)),
    // Uploads a file's bytes as the app does before pushing its manifest.
    file: async (project: string, text: string) => {
      const hash = createHash("sha256").update(text).digest("hex");
      const uploaded = await send("PUT", `/v2/blobs/${project}/${hash}`, text);
      assert.equal(uploaded.status, 200, JSON.stringify(uploaded.value));
      return {
        path: "content.md",
        hash,
        size: Buffer.byteLength(text),
        executable: false,
      };
    },
    close: async () => {
      server.closeAllConnections();
      await new Promise<void>((resolve) => server.close(() => resolve()));
      await pool.query("delete from orka.projects where created_by=$1", [
        owner,
      ]);
      await pool.query("delete from orka.devices where owner=$1", [owner]);
      await pool.query("delete from orka.intake where author=$1", [owner]);
      await pool.end();
      await rm(home, { recursive: true, force: true });
    },
  };
}

// A fake desktop heartbeats as the app's daemon does once the API advertises
// intake: it pushes with ?intake=1 and collects the receipts of its uploads
// with its next heartbeat and acknowledges each decision.
await test("a heartbeating device receives each upload receipt until it acknowledges it", async () => {
  const f = await fixture();
  try {
    assert.equal((await f.get("/v2/instance")).value.intake, 1);
    const project = await f.store.createProject(f.owner, "Intake");
    assert.equal((await f.get("/v2/projects/capabilities")).value.intake, 1);
    const device = randomUUID();
    assert.equal(
      (
        await f.post("/v2/devices", {
          id: device,
          name: "Mac",
          privateName: "Studio",
        })
      ).status,
      200,
    );
    const beat = async (intake = true, receiptAcks?: string[]) => {
      const response = await f.post(
        `/v2/sync/heartbeat${intake ? "?intake=1" : ""}`,
        { deviceId: device, projects: [], receiptAcks },
      );
      assert.equal(response.status, 200, JSON.stringify(response.value));
      return syncHeartbeatResponse.parse(response.value);
    };
    assert.deepEqual((await beat()).receipts, []);

    const resourceId = randomUUID();
    const change = async (
      text: string,
      baseRevision: number,
    ): Promise<Change> => ({
      version: 2,
      id: randomUUID(),
      projectId: project,
      deviceId: device,
      baseRevision,
      resource: {
        resourceId,
        kind: "memory",
        source: "codex",
        logicalPath: `codex/${resourceId}.md`,
        title: "Release notes",
        deleted: false,
        files: [await f.file(project, text)],
      },
    });
    const kept = await change("Release on Fridays.\n", 0);
    const first = await f.post("/v2/sync/push?intake=1", kept);
    assert.equal(first.status, 200, JSON.stringify(first.value));
    assert.deepEqual([first.value.outcome, first.value.reason], ["kept", null]);
    const revision = first.value.event.revision as number;

    // Pushing the same text again writes nothing.
    const repeat = await change("Release on Fridays.\n", revision);
    const dropped = await f.post("/v2/sync/push?intake=1", repeat);
    assert.deepEqual(dropped.value, {
      conflict: false,
      id: dropped.value.id,
      outcome: "dropped",
      reason: "unchanged",
    });

    // A token is refused on the spot and named, never repeated.
    const token = "ghp_" + "x".repeat(36);
    const secret = await change(`Deploy with ${token}\n`, revision);
    const refused = await f.post("/v2/sync/push?intake=1", secret);
    assert.equal(refused.status, 422);
    assert.equal(
      credentialRefusal.parse(refused.value).secretKind,
      "github_token",
    );
    assert.ok(!JSON.stringify(refused.value).includes(token));

    // A lost heartbeat response leaves its receipts available for redelivery.
    const receipts = (await beat()).receipts ?? [];
    assert.deepEqual(
      receipts.map((r: IntakeReceipt) => [
        r.requestId,
        r.outcome,
        r.reason,
        r.secretKind,
      ]),
      [
        [kept.id, "kept", null, undefined],
        [repeat.id, "dropped", "unchanged", undefined],
        [secret.id, "rejected", "credential_detected", "github_token"],
      ],
    );
    assert.equal(receipts[0].id, first.value.id);
    assert.equal(receipts[1].id, dropped.value.id);
    for (const receipt of receipts)
      assert.deepEqual(
        [receipt.via.kind, receipt.via.id, receipt.via.client],
        ["device", device, "Studio"],
      );
    assert.deepEqual((await beat()).receipts, receipts);
    assert.deepEqual(
      (
        await beat(
          true,
          receipts.map((r) => r.ackToken),
        )
      ).receipts,
      [],
    );
    // An app that doesn't ask gets the heartbeat it always got.
    assert.equal("receipts" in (await beat(false)), false);

    // The receipts can be read back later.
    const read = await f.get(
      `/v2/sync/receipts?ids=${receipts.map((r) => r.id).join(",")}`,
    );
    assert.equal(read.status, 200, JSON.stringify(read.value));
    assert.deepEqual(
      intakeReceiptsResponse
        .parse(read.value)
        .receipts.map((r) => r.outcome)
        .sort(),
      ["dropped", "kept", "rejected"],
    );
  } finally {
    await f.close();
  }
});
