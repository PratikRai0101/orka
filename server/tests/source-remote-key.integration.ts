import test from "node:test";
import assert from "node:assert/strict";
import { createHash, randomUUID } from "node:crypto";
import { mkdtemp } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import { Store } from "./bridge/store.js";
import { Blobs } from "./fixtures/blobs.js";
import { createApi } from "./bridge/main.js";
import { authSettings } from "./bridge/auth.js";

const key = (remote: string) =>
  createHash("sha256").update(`orka-remote-v1:${remote}`).digest("hex");

for (const mode of ["cloud", "self-hosted"] as const)
  await test(`a source is pinned to the first Git remote connected to it (${mode})`, async () => {
    const pool = new Pool({ connectionString: process.env.DATABASE_URL });
    const store = new Store(
      pool,
      new Blobs(await mkdtemp(join(tmpdir(), "orka-source-remote-"))),
    );
    const owner = randomUUID(),
      member = randomUUID(),
      outsider = randomUUID();
    const server = createApi(store, async (token) => token, undefined, {
      ...authSettings({}),
      mode,
    });
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const api = async (path: string, input?: unknown, user = owner) => {
      const response = await fetch(`http://127.0.0.1:${address.port}${path}`, {
        method: input === undefined ? "GET" : "POST",
        headers: {
          Authorization: `Bearer ${user}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: input === undefined ? undefined : JSON.stringify(input),
      });
      return {
        status: response.status,
        value: (await response.json()) as Record<string, unknown>,
      };
    };
    try {
      const project = await store.createProject(owner, "Pinned sources");
      await pool.query("insert into orka.members values($1,$2,'member')", [
        project,
        member,
      ]);
      const api1 = randomUUID(),
        web = randomUUID();
      await api("/v2/projects/sources", {
        projectId: project,
        sources: [
          { id: api1, name: "api" },
          { id: web, name: "web" },
        ],
      });
      assert.equal(
        (await api("/v2/projects/capabilities")).value.sourceRemoteKey,
        1,
      );
      const set = (sourceId: string, remoteKey: string, user = member) =>
        api(
          "/v2/projects/action",
          {
            action: "set-source-remote",
            projectId: project,
            sourceId,
            remoteKey,
          },
          user,
        );
      const reset = (sourceId: string, user = owner) =>
        api(
          "/v2/projects/action",
          { action: "reset-source-remote", projectId: project, sourceId },
          user,
        );
      const catalogKey = async (sourceId: string, user = owner) => {
        const projects = (await api("/v2/projects", undefined, user))
          .value as unknown as {
          id: string;
          sources: { id: string; remoteKey?: string }[];
        }[];
        return projects
          .find((p) => p.id === project)
          ?.sources.find((s) => s.id === sourceId)?.remoteKey;
      };
      const teamApi = key("github.com/team/api"),
        otherRepo = key("github.com/someone/other");

      // Unpinned until someone connects a checkout; older clients see no field.
      assert.equal(await catalogKey(api1), undefined);
      // A member (not only the owner) pins it, since a teammate may connect first.
      assert.deepEqual((await set(api1, teamApi)).value, {
        sourceId: api1,
        remoteKey: teamApi,
      });
      assert.equal(await catalogKey(api1, member), teamApi);
      // Same repo again (another Mac, or a retry) is accepted.
      assert.equal((await set(api1, teamApi, owner)).status, 200);
      // A different candidate gets the current pin, not its own key.
      const conflict = await set(api1, otherRepo);
      assert.equal(conflict.status, 200);
      assert.deepEqual(conflict.value, { sourceId: api1, remoteKey: teamApi });
      assert.equal(await catalogKey(api1), teamApi);
      // Pins are per source; simultaneous first writers learn the same winner.
      const race = await Promise.all([
        set(web, otherRepo),
        set(web, teamApi, owner),
      ]);
      const winner = await catalogKey(web);
      assert.ok(winner === otherRepo || winner === teamApi);
      for (const reply of race) {
        assert.equal(reply.status, 200);
        assert.deepEqual(reply.value, { sourceId: web, remoteKey: winner });
      }

      // Invalid input and outsiders are rejected.
      assert.equal((await set(api1, "not-a-digest")).status, 400);
      assert.equal((await set(api1, teamApi, outsider)).status, 403);
      assert.equal(
        (await set(randomUUID(), teamApi)).status,
        400,
        "A source from another project is not accepted",
      );

      // Only owners can reset, after which a new repo can be pinned.
      assert.equal((await reset(api1, member)).status, 403);
      assert.equal(await catalogKey(api1), teamApi);
      assert.deepEqual((await reset(api1)).value, {
        sourceId: api1,
        remoteKey: null,
      });
      assert.equal(await catalogKey(api1), undefined);
      assert.equal((await set(api1, otherRepo)).status, 200);
      assert.equal(await catalogKey(api1), otherRepo);

      // A saved GitHub link (including a renamed repository) constrains new pins.
      assert.equal((await reset(api1)).status, 200);
      const renamed = key("github.com/team/renamed");
      await pool.query(
        "insert into orka.source_repositories values($1,$2,$3,1)",
        [
          project,
          api1,
          {
            cloneUrl: "https://github.com/Team/Renamed.git",
            previousCloneUrls: ["https://github.com/team/api.git"],
          },
        ],
      );
      assert.equal((await set(api1, otherRepo)).status, 409);
      assert.equal(await catalogKey(api1), undefined);
      assert.equal((await set(api1, teamApi)).value.remoteKey, teamApi);
      assert.equal((await reset(api1)).status, 200);
      assert.equal((await set(api1, renamed)).value.remoteKey, renamed);

      // Removed sources cannot be pinned again.
      assert.equal(
        (
          await api("/v2/projects/sources/remove", {
            projectId: project,
            sourceId: web,
          })
        ).status,
        200,
      );
      assert.equal((await set(web, otherRepo)).status, 409);

      // Archived projects refuse changes.
      await pool.query(
        "update orka.projects set archived_at=now() where id=$1",
        [project],
      );
      assert.notEqual((await set(api1, otherRepo)).status, 200);
      assert.notEqual((await reset(api1)).status, 200);
    } finally {
      await new Promise((resolve) => server.close(resolve));
      await pool.end();
    }
  });
