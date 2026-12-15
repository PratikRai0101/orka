import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, realpath, rm } from "node:fs/promises";
import { createServer } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import { Store } from "./bridge/store.js";
import { createApi } from "./bridge/main.js";
import { Blobs, bytesHash } from "./fixtures/blobs.js";
import { acceptingMemoryResolver } from "./fixtures/memory-fixtures.js";
import type { MemoryResolver } from "./fixtures/memory-fixtures.js";
import { startTestMac, type TestMac } from "./fixtures/native-mac.js";

interface Project {
  id: string;
  role?: string;
  lifecycleRevision?: number;
  deletedAt?: string | null;
  archivedAt?: string | null;
  purged?: boolean;
  revoked?: boolean;
  detachedAt?: string;
  sources?: { id: string; path?: string | null }[];
}
interface Snapshot {
  projects: Project[];
  deletedProjects?: Project[];
  archivedProjects?: Project[];
  inactive?: Project[];
}
const enabled = Boolean(process.env.ORKA_TEST_NATIVE_BINARY);
const command = <T = Record<string, unknown>>(
  mac: TestMac,
  operation: string,
  input: Record<string, unknown> = {},
) => mac.request<T>({ action: "project", operation, input });
const snapshot = (mac: TestMac) =>
  mac.request<Snapshot>({ action: "snapshot" });

/** The server under test, without any native Mac process. */
async function serverFixture(resolver?: MemoryResolver) {
  const home = await mkdtemp(join(tmpdir(), "orka-project-native-"));
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const blobs = new Blobs(join(home, "server-blobs"));
  const store = new Store(pool, blobs, resolver);
  const owner = randomUUID(),
    member = randomUUID();
  const server = createApi(store, async (token) => token);
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const url = `http://127.0.0.1:${address.port}`;
  const api = async (
    path: string,
    input?: unknown,
    user = owner,
    status = 200,
  ) => {
    const response = await fetch(url + path, {
      method: input === undefined ? "GET" : "POST",
      headers: {
        Authorization: `Bearer ${user}`,
        "Content-Type": "application/json",
        "X-Orka-Governance": "1",
      },
      body: input === undefined ? undefined : JSON.stringify(input),
    });
    const value = await response.json();
    assert.equal(response.status, status, JSON.stringify(value));
    return value;
  };
  const close = async () => {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    await pool.end();
    await rm(home, { recursive: true, force: true });
  };
  return { home, pool, blobs, store, owner, member, url, api, close };
}

type Server = Awaited<ReturnType<typeof serverFixture>>;

/** The server fixture plus the native Mac helper used by the desktop tests. */
async function fixture(resolver?: MemoryResolver) {
  const f = await serverFixture(resolver);
  const macs: TestMac[] = [];
  const mac = async (
    name: string,
    user: string,
    project: string,
    origin = f.url,
    sources?: { id: string; name: string }[],
  ) => {
    const native = await startTestMac({
      home: f.home,
      name,
      user,
      project,
      url: origin,
      sources,
    });
    macs.push(native);
    await command(native, "list");
    return native;
  };
  return {
    ...f,
    mac,
    close: async () => {
      for (const native of macs.reverse()) await native.close();
      await f.close();
    },
  };
}

/** Upload bytes the way a desktop does before it sends the manifest. */
function fileOf(path: string, text: string) {
  const bytes = Buffer.from(text);
  return {
    path,
    hash: bytesHash(bytes),
    size: bytes.length,
    executable: false,
  };
}

async function upload(
  f: Server,
  user: string,
  project: string,
  path: string,
  text: string,
  status = 200,
) {
  const file = fileOf(path, text);
  const response = await fetch(`${f.url}/v2/blobs/${project}/${file.hash}`, {
    method: "PUT",
    headers: { Authorization: `Bearer ${user}`, "X-Orka-Governance": "1" },
    body: Buffer.from(text),
  });
  const value = await response.json();
  assert.equal(response.status, status, JSON.stringify(value));
  return { file, value };
}

async function blob(f: Server, user: string, project: string, hash: string) {
  const response = await fetch(`${f.url}/v2/blobs/${project}/${hash}`, {
    headers: { Authorization: `Bearer ${user}` },
  });
  assert.equal(response.status, 200);
  return response.text();
}

/** The refusals that hold a client's writes until the project is restored. */
const projectDeleted = {
  error: "Project access denied",
  code: "project_deleted",
};

async function sharedProject(f: Server, name: string, governed = false) {
  const project = await f.store.createProject(f.owner, name, governed);
  const invite = await f.api("/v2/invites", { projectId: project });
  await f.api("/v2/join", { token: invite.token }, f.member);
  await f.store.device(f.owner, f.owner, "Owner Mac");
  await f.store.device(f.member, f.member, "Member Mac");
  return project;
}

await test(
  "native recoverable deletion refuses an older service before sending any mutation",
  { skip: !enabled, timeout: 60000 },
  async () => {
    const f = await fixture();
    let mutationPosts = 0;
    const proxyErrors: unknown[] = [];
    const proxy = createServer((request, response) => {
      void (async () => {
        const chunks: Buffer[] = [];
        for await (const chunk of request) chunks.push(Buffer.from(chunk));
        const body = Buffer.concat(chunks);
        if (request.method === "POST" && request.url === "/v2/projects/action")
          mutationPosts += 1;
        const headers: Record<string, string> = {};
        for (const [name, value] of Object.entries(request.headers))
          if (typeof value === "string" && name !== "host")
            headers[name] = value;
        const upstream = await fetch(f.url + (request.url ?? "/"), {
          method: request.method,
          headers,
          body: body.length ? body : undefined,
        });
        if (request.url === "/v2/projects/capabilities") {
          const capabilities = await upstream.json();
          delete capabilities.softDelete;
          response.writeHead(upstream.status, {
            "Content-Type": "application/json",
          });
          response.end(JSON.stringify(capabilities));
        } else {
          response.writeHead(
            upstream.status,
            Object.fromEntries(upstream.headers),
          );
          response.end(Buffer.from(await upstream.arrayBuffer()));
        }
      })().catch((error: unknown) => {
        proxyErrors.push(error);
        response.writeHead(500, { "Content-Type": "application/json" });
        response.end(
          JSON.stringify({ error: "Lifecycle fixture proxy failed" }),
        );
      });
    });
    await new Promise<void>((resolve) => proxy.listen(0, "127.0.0.1", resolve));
    const address = proxy.address();
    assert.ok(address && typeof address !== "string");
    try {
      const name = "Older service";
      const project = await f.store.createProject(f.owner, name);
      const native = await f.mac(
        "older",
        f.owner,
        project,
        `http://127.0.0.1:${address.port}`,
      );
      for (const operation of ["delete", "purge"])
        await assert.rejects(
          command(native, operation, {
            projectId: project,
            requestId: randomUUID(),
            expectedRevision: 0,
            confirmation: name,
          }),
          /recoverable project deletion|[Uu]pdate the server/,
        );
      assert.equal(
        mutationPosts,
        0,
        "an older service interprets delete as permanent deletion",
      );
      assert.deepEqual(proxyErrors, []);
      assert.equal(
        (
          await f.pool.query("select 1 from orka.projects where id=$1", [
            project,
          ])
        ).rowCount,
        1,
      );
      assert.ok(
        (await snapshot(native)).projects.some((entry) => entry.id === project),
      );
    } finally {
      await f.close();
      await new Promise<void>((resolve) => proxy.close(() => resolve()));
    }
  },
);

await test(
  "native owner deletion and recovery preserve role, revision and folders across Macs",
  { skip: !enabled, timeout: 60000 },
  async () => {
    const f = await fixture();
    try {
      const name = "Cross-Mac recovery";
      const project = await f.store.createProject(f.owner, name);
      const first = await f.mac("first", f.owner, project);
      const second = await f.mac("second", f.owner, project);
      await command(first, "delete", {
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 0,
        confirmation: name,
      });
      const immediate = await snapshot(first);
      assert.ok(!immediate.projects.some((entry) => entry.id === project));
      const deleted = immediate.deletedProjects?.find(
        (entry) => entry.id === project,
      );
      assert.ok(deleted?.deletedAt);
      assert.equal(deleted.role, "owner");
      assert.equal(deleted.lifecycleRevision, 1);

      await command(second, "list");
      const secondDeleted = (await snapshot(second)).deletedProjects?.find(
        (entry) => entry.id === project,
      );
      assert.equal(secondDeleted?.role, "owner");
      assert.equal(secondDeleted.lifecycleRevision, 1);
      assert.equal(
        secondDeleted.sources?.[0].path,
        await realpath(second.sources[0].path),
      );
      const fresh = await f.mac(
        "fresh",
        f.owner,
        project,
        f.url,
        first.sources.map(({ id, name: sourceName }) => ({
          id,
          name: sourceName,
        })),
      );
      const freshDeleted = (await snapshot(fresh)).deletedProjects?.find(
        (entry) => entry.id === project,
      );
      assert.equal(freshDeleted?.role, "owner");
      assert.equal(freshDeleted.lifecycleRevision, 1);
      assert.equal(
        freshDeleted.sources?.[0].path,
        await realpath(fresh.sources[0].path),
      );

      await command(second, "restore", {
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 1,
      });
      const restored = (await snapshot(second)).projects.find(
        (entry) => entry.id === project,
      );
      assert.ok(
        restored,
        "the restore receipt must reactivate immediately without catalog polling",
      );
      assert.equal(restored.lifecycleRevision, 2);
      assert.equal(restored.deletedAt, null);
      assert.equal(restored.archivedAt, null);
      assert.equal(
        restored.sources?.[0].path,
        await realpath(second.sources[0].path),
      );
      for (const native of [first, fresh]) {
        await command(native, "list");
        assert.ok(
          (await snapshot(native)).projects.some(
            (entry) => entry.id === project,
          ),
        );
      }
      await command(second, "archive", {
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 2,
      });
      const archived = (await snapshot(second)).archivedProjects?.find(
        (entry) => entry.id === project,
      );
      assert.equal(archived?.role, "owner");
      assert.equal(archived.lifecycleRevision, 3);
      await command(second, "restore", {
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 3,
      });
      assert.ok(
        (await snapshot(second)).projects.some((entry) => entry.id === project),
      );
    } finally {
      await f.close();
    }
  },
);

await test(
  "native leave removes account membership on every Mac and purge tombstones detach remaining Macs",
  { skip: !enabled, timeout: 60000 },
  async () => {
    const f = await fixture();
    try {
      const name = "Membership and purge";
      const project = await f.store.createProject(
        f.owner,
        name,
        false,
        undefined,
        undefined,
        true,
      );
      const source = { id: randomUUID(), name: "Shared repository" };
      await f.api("/v2/projects/sources", {
        projectId: project,
        sources: [source],
      });
      const invite = await f.api("/v2/invites", { projectId: project });
      await f.api("/v2/join", { token: invite.token }, f.member);
      const first = await f.mac("member-first", f.member, project);
      const second = await f.mac("member-second", f.member, project);
      const owner = await f.mac("owner", f.owner, project);
      const catalog = await first.request<{ policyRevision: number }>({
        action: "governance",
        operation: "catalog",
        input: { projectId: project },
      });
      await command(first, "leave", {
        projectId: project,
        expectedPolicyRevision: catalog.policyRevision,
      });
      const left = (await snapshot(first)).inactive?.find(
        (entry) => entry.id === project,
      );
      assert.equal(left?.revoked, true);
      assert.ok(left.detachedAt);
      assert.equal(
        (
          await f.pool.query(
            "select 1 from orka.members where project_id=$1 and user_id=$2",
            [project, f.member],
          )
        ).rowCount,
        0,
      );
      const denial = await f.api(
        `/v2/sync/pull?projectId=${project}`,
        undefined,
        f.member,
        403,
      );
      assert.equal(denial.code, "not_member");
      await command(second, "list");
      assert.equal(
        (await snapshot(second)).inactive?.find((entry) => entry.id === project)
          ?.revoked,
        true,
      );
      assert.ok(
        (await snapshot(owner)).projects.some((entry) => entry.id === project),
      );

      await f.api("/v2/projects/action", {
        action: "delete",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 0,
        confirmation: name,
      });
      await f.api("/v2/projects/action", {
        action: "purge",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 1,
        confirmation: name,
      });
      await command(owner, "list");
      const purged = (await snapshot(owner)).inactive?.find(
        (entry) => entry.id === project,
      );
      assert.equal(purged?.purged, true);
      assert.equal(purged.revoked, true);
      assert.ok(purged.detachedAt);
      assert.equal(
        (
          await f.pool.query("select 1 from orka.projects where id=$1", [
            project,
          ])
        ).rowCount,
        0,
      );
    } finally {
      await f.close();
    }
  },
);

await test(
  "writes captured while a project is deleted are refused, then upload once after restore",
  { timeout: 60000 },
  async () => {
    const f = await serverFixture();
    try {
      const name = "Held uploads";
      const project = await sharedProject(f, name);
      const resourceId = randomUUID();
      const content = "# Runtime\nUse Node 24.\n";
      const held = fileOf("content.md", content);
      const change = {
        version: 2,
        id: randomUUID(),
        projectId: project,
        deviceId: f.member,
        baseRevision: 0,
        resource: {
          resourceId,
          kind: "memory",
          source: "claude",
          logicalPath: `claude/${randomUUID()}.md`,
          title: "Held memory",
          files: [held],
          deleted: false,
        },
      };
      await f.api("/v2/projects/action", {
        action: "delete",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 0,
        confirmation: name,
      });

      // A held push is refused by membership, before any receipt or blob check.
      assert.deepEqual(
        await f.api("/v2/sync/push", change, f.member, 403),
        projectDeleted,
      );
      assert.deepEqual(
        (await upload(f, f.member, project, held.path, content, 403)).value,
        projectDeleted,
      );
      await assert.rejects(f.blobs.read(project, held.hash), {
        code: "ENOENT",
      });
      const paused = await f.pool.query(
        "select revision from orka.projects where id=$1",
        [project],
      );
      assert.equal(paused.rows[0].revision, "0");
      for (const table of [
        "blobs",
        "blob_uploads",
        "resources",
        "receipts",
        "events",
      ])
        assert.equal(
          (
            await f.pool.query(
              `select 1 from orka.${table} where project_id=$1`,
              [project],
            )
          ).rowCount,
          0,
          `${table} must stay frozen while the project is deleted`,
        );

      await f.api("/v2/projects/action", {
        action: "restore",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 1,
      });
      await upload(f, f.member, project, held.path, content);
      const accepted = await f.api("/v2/sync/push", change, f.member);
      assert.equal(accepted.event.revision, 1);
      assert.equal(accepted.event.resource.resourceId, resourceId);
      assert.deepEqual(accepted.event.resource.files, [held]);
      assert.deepEqual(
        await f.api("/v2/sync/push", change, f.member),
        accepted,
      );
      assert.equal(await blob(f, f.member, project, held.hash), content);

      const restored = await f.pool.query(
        "select revision from orka.projects where id=$1",
        [project],
      );
      assert.equal(restored.rows[0].revision, "1");
      for (const table of ["resources", "receipts", "events"])
        assert.equal(
          (
            await f.pool.query(
              `select 1 from orka.${table} where project_id=$1`,
              [project],
            )
          ).rowCount,
          1,
          `${table} must record the held change exactly once`,
        );
    } finally {
      await f.close();
    }
  },
);

await test(
  "a committed request retried while deleted is refused, then returns its original receipt after restore",
  { timeout: 60000 },
  async () => {
    const f = await serverFixture();
    try {
      const name = "Committed retry";
      const project = await sharedProject(f, name);
      const resourceId = randomUUID();
      const change = {
        version: 2,
        id: randomUUID(),
        projectId: project,
        deviceId: f.member,
        baseRevision: 0,
        resource: {
          resourceId,
          kind: "memory",
          source: "claude",
          logicalPath: `claude/${randomUUID()}.md`,
          title: "Committed retry memory",
          files: [
            (
              await upload(
                f,
                f.member,
                project,
                "content.md",
                "# Runtime\nUse Node 22.\n",
              )
            ).file,
          ],
          deleted: false,
        },
      };
      const committed = await f.api("/v2/sync/push", change, f.member);
      assert.equal(committed.event.revision, 1);

      await f.api("/v2/projects/action", {
        action: "delete",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 0,
        confirmation: name,
      });
      // Membership is checked before the retry receipt, so a lost response
      // cannot be recovered until the project is restored.
      assert.deepEqual(
        await f.api("/v2/sync/push", change, f.member, 403),
        projectDeleted,
      );
      assert.equal(
        (
          await f.pool.query("select revision from orka.projects where id=$1", [
            project,
          ])
        ).rows[0].revision,
        "1",
      );

      await f.api("/v2/projects/action", {
        action: "restore",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 1,
      });
      assert.deepEqual(
        await f.api(
          "/v2/sync/push",
          { ...change, baseRevision: committed.event.revision },
          f.member,
          409,
        ),
        { error: "Retry ID reused with different content" },
      );
      assert.deepEqual(
        await f.api("/v2/sync/push", change, f.member),
        committed,
      );
      assert.equal(
        (
          await f.pool.query("select revision from orka.projects where id=$1", [
            project,
          ])
        ).rows[0].revision,
        "1",
      );
      for (const table of ["resources", "receipts", "events"])
        assert.equal(
          (
            await f.pool.query(
              `select 1 from orka.${table} where project_id=$1`,
              [project],
            )
          ).rowCount,
          1,
          `${table} must stay at one row after the committed retry`,
        );
    } finally {
      await f.close();
    }
  },
);

await test(
  "a memory edit based on a stale revision consolidates after restore",
  { timeout: 60000 },
  async () => {
    const f = await serverFixture(acceptingMemoryResolver());
    try {
      const name = "Held memory consolidation";
      const project = await sharedProject(f, name);
      const resourceId = randomUUID();
      const logicalPath = `claude/${randomUUID()}.md`;
      const original =
        "# Runtime\nUse Node 22.\n# Verification\nRun npm test.\n";
      const accepted =
        "# Runtime\nUse Node 24.\n# Verification\nRun npm test.\n";
      const held = `${original}Use pnpm.\n`;
      const resource = {
        resourceId,
        kind: "memory",
        source: "claude",
        logicalPath,
        title: "Held memory",
        deleted: false,
      };
      const change = (
        user: string,
        baseRevision: number,
        files: ReturnType<typeof fileOf>[],
      ) => ({
        version: 2,
        id: randomUUID(),
        projectId: project,
        deviceId: user,
        baseRevision,
        resource: { ...resource, files },
      });
      const created = await f.api(
        "/v2/sync/push",
        change(f.member, 0, [
          (await upload(f, f.member, project, "content.md", original)).file,
        ]),
        f.member,
      );
      const baseRevision = created.event.revision;
      assert.equal(baseRevision, 1);

      await f.api("/v2/projects/action", {
        action: "delete",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 0,
        confirmation: name,
      });
      // Both members edit the same stale base while the project is deleted.
      // The file hashes are only local, so this also proves the refusal comes
      // from membership rather than from an unreadable blob.
      const memberChange = change(f.member, baseRevision, [
        fileOf("content.md", accepted),
      ]);
      const ownerChange = change(f.owner, baseRevision, [
        fileOf("content.md", held),
      ]);
      assert.deepEqual(
        await f.api("/v2/sync/push", memberChange, f.member, 403),
        projectDeleted,
      );
      assert.deepEqual(
        await f.api("/v2/sync/push", ownerChange, f.owner, 403),
        projectDeleted,
      );

      await f.api("/v2/projects/action", {
        action: "restore",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 1,
      });
      // Upload the held bytes after restore, then resend the unchanged manifests.
      await upload(f, f.member, project, "content.md", accepted);
      await upload(f, f.owner, project, "content.md", held);
      const first = await f.api("/v2/sync/push", memberChange, f.member);
      assert.equal(first.event.revision, 2);
      // The second upload still names the frozen base revision, so it
      // consolidates instead of being refused as a stale exact version.
      const second = await f.api("/v2/sync/push", ownerChange, f.owner);
      assert.equal(second.event.revision, 3);
      assert.deepEqual(second.event.conflicts, []);
      assert.equal(
        await blob(f, f.owner, project, second.event.resource.files[0].hash),
        `${accepted}Use pnpm.\n`,
      );
      assert.equal(second.event.resource.revision, 3);
      // The first held edit needed the resolver for its own single-sided
      // replacement, and the stale-base edit still merged on top of it.
      assert.equal(first.event.memoryResolutions[0].choice, "accept_incoming");
      assert.equal(
        (
          await f.pool.query("select revision from orka.projects where id=$1", [
            project,
          ])
        ).rows[0].revision,
        "3",
      );
    } finally {
      await f.close();
    }
  },
);

await test(
  "a governed exact-version edit against a stale base returns 409 after restore",
  { timeout: 60000 },
  async () => {
    const f = await serverFixture();
    try {
      const name = "Held governed skill";
      const project = await sharedProject(f, name, true);
      const resourceId = randomUUID();
      const resource = {
        resourceId,
        kind: "skill",
        source: "shared",
        logicalPath: `skill-${resourceId}`,
        title: "Held skill",
        deleted: false,
      };
      const change = (
        user: string,
        baseRevision: number,
        files: ReturnType<typeof fileOf>[],
      ) => ({
        version: 2,
        id: randomUUID(),
        projectId: project,
        deviceId: user,
        baseRevision,
        resource: { ...resource, files },
      });
      const created = await f.api(
        "/v2/sync/push",
        change(f.member, 0, [
          (
            await upload(
              f,
              f.member,
              project,
              "SKILL.md",
              "# Skill\nOriginal steps.\n",
            )
          ).file,
        ]),
        f.member,
      );
      const baseRevision = created.event.revision;
      assert.equal(baseRevision, 1);

      await f.api("/v2/projects/action", {
        action: "delete",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 0,
        confirmation: name,
      });
      const memberChange = change(f.member, baseRevision, [
        fileOf("SKILL.md", "# Skill\nMember steps.\n"),
      ]);
      const ownerChange = change(f.owner, baseRevision, [
        fileOf("SKILL.md", "# Skill\nOwner steps.\n"),
      ]);
      assert.deepEqual(
        await f.api("/v2/sync/push", memberChange, f.member, 403),
        projectDeleted,
      );
      assert.deepEqual(
        await f.api("/v2/sync/push", ownerChange, f.owner, 403),
        projectDeleted,
      );

      await f.api("/v2/projects/action", {
        action: "restore",
        projectId: project,
        requestId: randomUUID(),
        expectedRevision: 1,
      });
      await upload(
        f,
        f.member,
        project,
        "SKILL.md",
        "# Skill\nMember steps.\n",
      );
      await upload(f, f.owner, project, "SKILL.md", "# Skill\nOwner steps.\n");
      const first = await f.api("/v2/sync/push", memberChange, f.member);
      assert.equal(first.event.revision, 2);
      // Governed instructions, skills and plans stay exact-version, so the
      // held stale-base edit is an error row the client must refresh.
      const refused = await f.api("/v2/sync/push", ownerChange, f.owner, 409);
      assert.match(
        refused.error,
        /Resource changed; refresh and review the exact version again/,
      );
      assert.equal(
        (
          await f.pool.query(
            "select 1 from orka.receipts where project_id=$1 and id=$2",
            [project, ownerChange.id],
          )
        ).rowCount,
        0,
      );
      const persisted = await f.pool.query(
        "select payload from orka.resources where project_id=$1 and id=$2",
        [project, resourceId],
      );
      assert.equal(persisted.rows[0].payload.revision, 2);
      assert.deepEqual(
        persisted.rows[0].payload.files,
        first.event.resource.files,
      );
      assert.equal(
        (
          await f.pool.query("select revision from orka.projects where id=$1", [
            project,
          ])
        ).rows[0].revision,
        "2",
      );
    } finally {
      await f.close();
    }
  },
);
