import test from "node:test";
import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import { change, type Resource } from "@portable/protocol";
import { Store } from "./bridge/store.js";
import { Blobs, bytesHash } from "./fixtures/blobs.js";
import { createApi } from "./bridge/main.js";
import { authSettings } from "./bridge/auth.js";

for (const mode of ["cloud", "self-hosted"] as const)
  await test(`owners can merge duplicate repository sources and retain sync and access (${mode})`, async () => {
    const pool = new Pool({ connectionString: process.env.DATABASE_URL });
    const directory = await mkdtemp(join(tmpdir(), "orka-source-merge-"));
    const store = new Store(pool, new Blobs(directory));
    const owner = randomUUID(),
      member = randomUUID(),
      device = randomUUID();
    const server = createApi(store, async (token) => token, undefined, {
      ...authSettings({}),
      mode,
    });
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const origin = `http://127.0.0.1:${address.port}`;
    const api = async (path: string, input?: unknown, user: string = owner) => {
      const response = await fetch(origin + path, {
        method: input === undefined ? "GET" : "POST",
        headers: {
          Authorization: `Bearer ${user}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: input === undefined ? undefined : JSON.stringify(input),
      });
      return { status: response.status, value: await response.json() };
    };
    try {
      const projectId = await store.createProject(owner, "Merge sources", true);
      const sourceId = randomUUID(),
        targetSourceId = randomUUID(),
        otherSourceId = randomUUID();
      await pool.query("insert into orka.members values($1,$2,'member')", [
        projectId,
        member,
      ]);
      await store.device(owner, device, "Mac");
      assert.equal(
        (await api("/v2/projects/capabilities")).value.sourcesMerge,
        1,
      );
      const registered = await api("/v2/projects/sources", {
        projectId,
        sources: [
          { id: sourceId, name: "before" },
          { id: targetSourceId, name: "after" },
          { id: otherSourceId, name: "unrelated" },
        ],
      });
      assert.equal(registered.status, 200);
      const link = {
        id: "4242",
        fullName: "fixtures/after",
        cloneUrl: "https://github.com/fixtures/after.git",
        previousCloneUrls: ["https://github.com/fixtures/before.git"],
        defaultBranch: "main",
        private: false,
      };
      const remoteKey = createHash("sha256")
        .update("orka-remote-v1:github.com/fixtures/before")
        .digest("hex");
      await pool.query(
        "update orka.project_sources set remote_key=$3 where project_id=$1 and id=any($2::uuid[])",
        [projectId, [sourceId, otherSourceId], remoteKey],
      );
      await pool.query(
        "insert into orka.source_repositories values($1,$2,$3,1),($1,$4,$5,1)",
        [
          projectId,
          targetSourceId,
          link,
          otherSourceId,
          {
            ...link,
            id: "4243",
            fullName: "fixtures/unrelated",
            cloneUrl: "https://github.com/fixtures/unrelated.git",
          },
        ],
      );
      const merge = { projectId, sourceId, targetSourceId };
      const mergePath = "/v2/projects/sources/merge";
      assert.equal((await api(mergePath, merge, member)).status, 403);
      assert.equal(
        (await api(mergePath, { ...merge, sourceId: otherSourceId })).status,
        409,
      );
      assert.equal(
        (await api(mergePath, { ...merge, targetSourceId: randomUUID() }))
          .status,
        404,
      );

      const upload = async (folder: string, content: string) => {
        const bytes = Buffer.from(content),
          hash = bytesHash(bytes);
        const response = await fetch(
          `${origin}/v2/blobs/${projectId}/${hash}`,
          {
            method: "PUT",
            headers: {
              Authorization: `Bearer ${owner}`,
              "X-Orka-Governance": "1",
            },
            body: bytes,
          },
        );
        assert.equal(response.status, 200);
        return change.parse({
          version: 2,
          id: randomUUID(),
          projectId,
          deviceId: device,
          baseRevision: 0,
          resource: {
            resourceId: randomUUID(),
            sourceId: folder,
            kind: "memory",
            source: "shared",
            logicalPath: "instructions/AGENTS.md",
            title: content,
            files: [
              {
                path: "content.md",
                hash,
                size: bytes.length,
                executable: false,
              },
            ],
            deleted: false,
          },
        });
      };
      const historical = await upload(sourceId, "Restricted historical memory");
      const current = await upload(targetSourceId, "Visible current memory");
      const oldRevision = await api("/v2/sync/push", historical);
      assert.equal(oldRevision.status, 200, JSON.stringify(oldRevision.value));
      assert.equal((await api("/v2/sync/push", current)).status, 200);

      const governance = (action: string, input = {}) =>
        api("/v2/governance/action", {
          action,
          input: { projectId, ...input },
        });
      const policy = await governance("catalog");
      const grant = await governance("access", {
        resourceId: historical.resource.resourceId,
        userId: member,
        rule: { mode: "hidden", canShare: false },
        expectedPolicyRevision: policy.value.policyRevision,
      });
      assert.equal(grant.status, 200, JSON.stringify(grant.value));
      const visible = async (viewer: string) => {
        const pull = await api(
          `/v2/sync/pull?projectId=${projectId}&cursor=0&governance=1`,
          undefined,
          viewer,
        );
        assert.equal(pull.status, 200, JSON.stringify(pull.value));
        return pull.value.events.map(
          ({ resource }: { resource: Resource }) => resource,
        );
      };
      const ownerBefore = await visible(owner);
      const memberBefore = await visible(member);
      assert.deepEqual(
        ownerBefore.map((item: Resource) => item.sourceId),
        [sourceId, targetSourceId],
      );
      assert.deepEqual(
        memberBefore.map((item: Resource) => item.sourceId),
        [targetSourceId],
      );

      for (const result of await Promise.all([
        api(mergePath, merge),
        api(mergePath, merge),
      ])) {
        assert.equal(result.status, 200, JSON.stringify(result.value));
        assert.deepEqual(result.value, {
          sourceId,
          mergedIntoSourceId: targetSourceId,
        });
      }
      const catalog = (await api("/v2/projects", undefined, member)).value;
      const sources = catalog.find(
        (item: { id: string }) => item.id === projectId,
      ).sources;
      assert.equal(
        sources.find((source: { id: string }) => source.id === sourceId)
          .mergedIntoSourceId,
        targetSourceId,
      );
      assert.equal(
        sources.find((source: { id: string }) => source.id === sourceId)
          .removedAt,
        undefined,
      );
      assert.deepEqual(await visible(owner), ownerBefore);
      assert.deepEqual(await visible(member), memberBefore);
      const logs = await pool.query(
        "select payload from orka.management_logs where project_id=$1 and payload->>'action'='project.source_merged'",
        [projectId],
      );
      assert.equal(logs.rowCount, 1);
      assert.equal(logs.rows[0].payload.targetSourceId, targetSourceId);

      const edited = await api("/v2/sync/push", {
        ...historical,
        id: randomUUID(),
        baseRevision: oldRevision.value.event.resource.revision,
        resource: { ...historical.resource, title: "Existing source edit" },
      });
      assert.equal(edited.status, 200, JSON.stringify(edited.value));
      assert.equal(edited.value.event.resource.sourceId, sourceId);
      assert.deepEqual(await visible(member), memberBefore);

      // Two live rows remain after the merge, leaving room for 98 more.
      await pool.query(
        "insert into orka.project_sources(project_id,id,name) select $1,gen_random_uuid(),'Fixture '||i from generate_series(1,97) i",
        [projectId],
      );
      const register = (id: string, name: string) =>
        api("/v2/projects/sources", { projectId, sources: [{ id, name }] });
      assert.equal((await register(sourceId, "before")).status, 409);
      const finalSource = await register(randomUUID(), "Last source");
      assert.equal(finalSource.status, 200, JSON.stringify(finalSource.value));
      assert.equal(finalSource.value.sources.length, 100);
      assert.ok(
        !finalSource.value.sources.some(
          (row: { id: string }) => row.id === sourceId,
        ),
      );
      assert.equal((await register(randomUUID(), "Over quota")).status, 400);
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
      await store.close();
      await pool.end();
      await rm(directory, { recursive: true, force: true });
    }
  });
