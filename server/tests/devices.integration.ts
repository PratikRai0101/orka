import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import { Store } from "./bridge/store.js";
import { authSettings, type AuthSettings } from "./bridge/auth.js";
import { Blobs } from "./fixtures/blobs.js";
import { createApi } from "./bridge/main.js";
import { acceptingMemoryResolver } from "./fixtures/memory-fixtures.js";

const families = [
  "laptop",
  "all-in-one",
  "mac-mini",
  "mac-studio",
  "mac-pro",
  "generic",
] as const;
async function fixture(settings?: AuthSettings) {
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const home = await mkdtemp(join(tmpdir(), "orka-devices-"));
  const owner = randomUUID(),
    outsider = randomUUID();
  const store = new Store(pool, new Blobs(home), acceptingMemoryResolver());
  const server = createApi(store, async (token) => token, undefined, settings);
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
    home,
    owner,
    outsider,
    store,
    url,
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

await test("device registration persists all six families and never downgrades known hardware on missing/Generic reports", async () => {
  const f = await fixture();
  try {
    assert.equal(
      (await f.api("/v2/projects/capabilities")).value.deviceHardware,
      1,
    );
    const ids = families.map(() => randomUUID());
    for (const [index, family] of families.entries()) {
      assert.equal(
        (
          await f.api("/v2/devices", {
            id: ids[index],
            name: `Renamed computer ${index}`,
            hardwareFamily: family,
          })
        ).status,
        200,
      );
    }
    const listed = (await f.api("/v2/devices")).value as {
      id: string;
      hardwareFamily: string;
    }[];
    assert.equal(listed.length, 6);
    for (const [index, family] of families.entries()) {
      assert.equal(
        listed.find((row) => row.id === ids[index])?.hardwareFamily,
        family,
      );
      const stored = await f.pool.query(
        "select hardware_family from orka.devices where id=$1",
        [ids[index]],
      );
      assert.equal(stored.rows[0].hardware_family, family);
    }
    for (const report of [{}, { hardwareFamily: "generic" }]) {
      assert.equal(
        (
          await f.api("/v2/devices", {
            id: ids[0],
            name: "Misleading Mac Pro name",
            ...report,
          })
        ).status,
        200,
      );
      assert.equal(
        (await f.api("/v2/devices")).value.find(
          (row: { id: string }) => row.id === ids[0],
        ).hardwareFamily,
        "laptop",
      );
    }
    // An initially unknown remote Mac updates when it reports real metadata.
    assert.equal(
      (
        await f.api("/v2/devices", {
          id: ids[5],
          name: "MacBook Air",
          hardwareFamily: "mac-studio",
        })
      ).status,
      200,
    );
    assert.equal(
      (await f.api("/v2/devices")).value.find(
        (row: { id: string }) => row.id === ids[5],
      ).hardwareFamily,
      "mac-studio",
    );
    const legacy = randomUUID();
    assert.equal(
      (await f.api("/v2/devices", { id: legacy, name: "Mac Studio" })).status,
      200,
    );
    assert.equal(
      (await f.api("/v2/devices")).value.find(
        (row: { id: string }) => row.id === legacy,
      ).hardwareFamily,
      null,
    );
    for (const hardwareFamily of [
      "future-family",
      "MacBook Pro",
      "",
      null,
      42,
    ]) {
      assert.equal(
        (
          await f.api("/v2/devices", {
            id: ids[0],
            name: "Office",
            hardwareFamily,
          })
        ).status,
        400,
      );
    }
    assert.equal(
      (
        await f.api(
          "/v2/devices",
          { id: ids[0], name: "Stolen", hardwareFamily: "mac-pro" },
          f.outsider,
        )
      ).status,
      403,
    );
    assert.deepEqual(
      (await f.api("/v2/devices", undefined, f.outsider)).value,
      [],
    );
    assert.equal(
      (await f.api("/v2/devices")).value.find(
        (row: { id: string }) => row.id === ids[0],
      ).hardwareFamily,
      "laptop",
    );
  } finally {
    await f.close();
  }
});

for (const mode of ["cloud", "self-hosted"])
  await test(`only the device owner sees its computer name in ${mode}`, async () => {
    const f = await fixture(authSettings({ DEPLOYMENT_MODE: mode }));
    try {
      const member = f.outsider;
      const project = await f.store.createProject(f.owner, "Shared project");
      await f.pool.query("insert into orka.members values($1,$2,'member')", [
        project,
        member,
      ]);
      const deviceId = randomUUID(),
        session = randomUUID();
      const name = "Member’s Studio Mac";
      const registration = { id: deviceId, name: "Mac", privateName: name };
      assert.equal(
        (await f.api("/v2/devices", registration, member)).status,
        200,
      );
      assert.equal(
        (await f.api("/v2/devices", { ...registration, privateName: "Other" }))
          .status,
        403,
      );
      // A client that cannot report its computer name preserves the private one.
      assert.equal(
        (await f.api("/v2/devices", { id: deviceId, name: "Mac" }, member))
          .status,
        200,
      );
      assert.equal(
        (await f.api("/v2/devices", undefined, member)).value[0].name,
        name,
      );
      assert.deepEqual((await f.api("/v2/devices")).value, []);
      assert.equal(
        (
          await f.api(
            "/v2/presence",
            {
              projectId: project,
              deviceId,
              sessions: [session],
            },
            member,
          )
        ).status,
        200,
      );

      const pull = `/v2/sync/pull?projectId=${project}`;
      const presence = {
        resource_id: session,
        device_id: deviceId,
        owner: member,
      };
      assert.deepEqual((await f.api(pull, undefined, member)).value.presence, [
        { ...presence, name },
      ]);
      assert.deepEqual((await f.api(pull)).value.presence, [
        { ...presence, name: "Mac" },
      ]);
      const oldReader = await f.pool.query(
        "select d.name from orka.presence p join orka.devices d on d.id=p.device_id where p.project_id=$1",
        [project],
      );
      assert.deepEqual(oldReader.rows, [{ name: "Mac" }]);
      assert.equal(
        (
          await f.api(
            "/v2/devices",
            { ...registration, privateName: "Mac" },
            member,
          )
        ).status,
        200,
      );
      assert.equal(
        (await f.api("/v2/devices", undefined, member)).value[0].name,
        "Mac",
      );
      assert.equal(
        (await f.api("/v2/projects/capabilities")).value.privateDeviceNames,
        1,
      );
    } finally {
      await f.close();
    }
  });

await test("device registrations from an older API keep the shared label generic", async () => {
  const f = await fixture();
  try {
    const id = randomUUID();
    // The previous API uses this statement for both first registration and refresh.
    const oldRegistration = `insert into orka.devices(id,owner,name,last_seen,hardware_family)
      values($1,$2,$3,now(),$4) on conflict(id) do update set name=excluded.name,last_seen=now(),
      hardware_family=coalesce(nullif(excluded.hardware_family,'generic'),orka.devices.hardware_family,excluded.hardware_family)
      where orka.devices.owner=excluded.owner returning id`;
    await f.pool.query(oldRegistration, [
      id,
      f.owner,
      "Older API Mac",
      "laptop",
    ]);
    const renamed = "Renamed workstation";
    await f.pool.query(oldRegistration, [id, f.owner, renamed, null]);
    assert.deepEqual(
      (
        await f.pool.query(
          "select name,private_name,hardware_family from orka.devices where id=$1",
          [id],
        )
      ).rows,
      [
        {
          name: "Mac",
          private_name: "Older API Mac",
          hardware_family: "laptop",
        },
      ],
    );
    assert.equal((await f.api("/v2/devices")).value[0].name, "Older API Mac");
    assert.equal(
      (await f.api("/v2/devices", { id, name: "Mac", privateName: renamed }))
        .status,
      200,
    );
    assert.equal((await f.api("/v2/devices")).value[0].name, renamed);
    assert.equal(
      (await f.pool.query("select name from orka.devices where id=$1", [id]))
        .rows[0].name,
      "Mac",
    );
  } finally {
    await f.close();
  }
});

await test("the device list drops a Mac unseen for 30 days until it registers again", async () => {
  const f = await fixture();
  try {
    const [recent, quiet, stale] = [randomUUID(), randomUUID(), randomUUID()];
    for (const id of [recent, quiet, stale])
      await f.api("/v2/devices", { id, name: "Mac", hardwareFamily: "laptop" });
    await f.pool.query(
      "update orka.devices set last_seen=now()-interval '29 days' where id=$1",
      [quiet],
    );
    await f.pool.query(
      "update orka.devices set last_seen=now()-interval '31 days' where id=$1",
      [stale],
    );
    const listed = async () =>
      ((await f.api("/v2/devices")).value as { id: string }[])
        .map((row) => row.id)
        .sort();
    assert.deepEqual(await listed(), [recent, quiet].sort());
    const kept = await f.pool.query(
      "select hardware_family from orka.devices where id=$1",
      [stale],
    );
    assert.equal(kept.rows[0].hardware_family, "laptop");
    assert.equal(
      (await f.api("/v2/devices", { id: stale, name: "Mac" })).status,
      200,
    );
    assert.deepEqual(await listed(), [recent, quiet, stale].sort());
  } finally {
    await f.close();
  }
});

await test(
  "native registration, Settings query, and snapshot retain This Mac hardware with older-service responses",
  { skip: !process.env.ORKA_TEST_NATIVE_BINARY },
  async () => {
    const f = await fixture();
    const { startTestMac } = await import("./fixtures/native-mac.js");
    let older = false;
    let legacyRegistration: { name: string; privateName?: string } | undefined;
    const proxy = createServer((request, response) => {
      void (async () => {
        const chunks: Buffer[] = [];
        for await (const chunk of request) chunks.push(Buffer.from(chunk));
        const body = Buffer.concat(chunks);
        if (older && request.method === "POST" && request.url === "/v2/devices")
          legacyRegistration = JSON.parse(body.toString());
        const upstream = await fetch(f.url + request.url, {
          method: request.method,
          headers: {
            Authorization: request.headers.authorization ?? "",
            "Content-Type": "application/json",
            "X-Orka-Governance": "1",
          },
          ...(body.length ? { body } : {}),
        });
        const value = await upstream.json();
        if (older && request.method === "GET") {
          if (request.url === "/v2/projects/capabilities") {
            delete value.deviceHardware;
            delete value.privateDeviceNames;
          }
          if (request.url === "/v2/devices")
            for (const row of value) delete row.hardwareFamily;
        }
        response.writeHead(upstream.status, {
          "Content-Type": "application/json",
        });
        response.end(JSON.stringify(value));
      })().catch((error: Error) => {
        response.writeHead(500);
        response.end(JSON.stringify({ error: error.message }));
      });
    });
    await new Promise<void>((resolve) => proxy.listen(0, "127.0.0.1", resolve));
    const address = proxy.address();
    assert.ok(address && typeof address !== "string");
    const url = `http://127.0.0.1:${address.port}`;
    let mac: Awaited<ReturnType<typeof startTestMac>> | undefined;
    try {
      const project = await f.store.createProject(
        f.owner,
        "Device hardware native acceptance",
      );
      mac = await startTestMac({
        home: f.home,
        name: "native",
        user: f.owner,
        project,
        url,
      });
      await mac.request({ action: "sync" });
      const snapshot = await mac.request<{
        deviceId: string;
        localHardwareFamily: string;
        devices: { id: string; hardwareFamily: string }[];
      }>({ action: "snapshot" });
      assert.ok(
        families
          .slice(0, 5)
          .includes(snapshot.localHardwareFamily as (typeof families)[0]),
      );
      assert.equal(
        snapshot.devices.find((row) => row.id === snapshot.deviceId)
          ?.hardwareFamily,
        snapshot.localHardwareFamily,
      );
      const persisted = await f.pool.query(
        "select hardware_family from orka.devices where id=$1",
        [snapshot.deviceId],
      );
      assert.equal(
        persisted.rows[0].hardware_family,
        snapshot.localHardwareFamily,
      );
      const remote = randomUUID(),
        unknown = randomUUID();
      await f.api("/v2/devices", {
        id: remote,
        name: "Misleading MacBook Air",
        hardwareFamily: "mac-pro",
      });
      await f.api("/v2/devices", {
        id: unknown,
        name: "Misleading Mac Studio",
      });
      const context = { user: f.owner, service: url };
      const before = await mac.request<
        { id: string; hardwareFamily: string }[]
      >({ action: "settings", operation: "devices", context });
      assert.equal(
        before.find((row) => row.id === remote)?.hardwareFamily,
        "mac-pro",
      );
      assert.equal(
        before.find((row) => row.id === unknown)?.hardwareFamily,
        "generic",
      );
      older = true;
      const after = await mac.request<typeof before>({
        action: "settings",
        operation: "devices",
        context,
      });
      assert.equal(
        after.find((row) => row.id === snapshot.deviceId)?.hardwareFamily,
        snapshot.localHardwareFamily,
      );
      assert.equal(
        after.find((row) => row.id === remote)?.hardwareFamily,
        "mac-pro",
      );
      assert.equal(
        after.find((row) => row.id === unknown)?.hardwareFamily,
        "generic",
      );
      assert.equal(after.length, 3);
      await mac.request({ action: "sync" });
      assert.ok(legacyRegistration);
      assert.equal(legacyRegistration.name, "Mac");
      assert.ok(!Object.hasOwn(legacyRegistration, "privateName"));
      const refreshed = await mac.request<typeof snapshot>({
        action: "snapshot",
      });
      assert.equal(
        refreshed.devices.find((row) => row.id === snapshot.deviceId)
          ?.hardwareFamily,
        snapshot.localHardwareFamily,
      );
      assert.equal(
        refreshed.devices.find((row) => row.id === remote)?.hardwareFamily,
        "mac-pro",
      );
      older = false;
      await f.api("/v2/devices", {
        id: unknown,
        name: "Misleading Mac Studio",
        hardwareFamily: "mac-mini",
      });
      const updated = await mac.request<typeof before>({
        action: "settings",
        operation: "devices",
        context,
      });
      assert.equal(
        updated.find((row) => row.id === unknown)?.hardwareFamily,
        "mac-mini",
      );
    } finally {
      await mac?.close();
      proxy.closeAllConnections();
      await new Promise<void>((resolve) => proxy.close(() => resolve()));
      await f.close();
    }
  },
);
