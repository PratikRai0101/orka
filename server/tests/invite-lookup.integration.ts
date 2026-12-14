import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { createServer } from "node:http";
import { Pool } from "pg";
import { createApi } from "./bridge/main.js";
import { authSettings } from "./bridge/auth.js";
import { Store } from "./bridge/store.js";
import { Blobs } from "./fixtures/blobs.js";

await test("invites are found by the verified sign-in address and accepted without a link", async () => {
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const store = new Store(pool, new Blobs("unused-invite-lookup-test"));
  const owner = randomUUID(),
    recipient = randomUUID(),
    stranger = randomUUID();
  let verified = true;
  const provider = createServer((req, res) => {
    void (async () => {
      res.setHeader("Content-Type", "application/json");
      if (req.url === "/user") {
        const id = req.headers.authorization?.slice(7);
        res.end(
          JSON.stringify({
            id,
            email:
              id === recipient ? "Recipient@Example.com" : `${id}@example.com`,
            email_confirmed_at:
              verified || id !== recipient ? new Date().toISOString() : null,
          }),
        );
        return;
      }
      for await (const chunk of req) void chunk;
      res.end(JSON.stringify({ id: "captured" }));
    })().catch(() => res.destroy());
  });
  await new Promise<void>((resolve) =>
    provider.listen(0, "127.0.0.1", resolve),
  );
  const providerAddress = provider.address();
  assert.ok(providerAddress && typeof providerAddress !== "string");
  const providerUrl = `http://127.0.0.1:${providerAddress.port}`;
  const previous = { ...process.env };
  Object.assign(process.env, {
    RESEND_API_KEY: "re_fixture",
    RESEND_FROM: "Orka <invite@example.com>",
    RESEND_API_URL: providerUrl,
  });
  const server = createApi(
    store,
    async (id) => id,
    providerUrl,
    authSettings({
      PUBLIC_URL: "https://team.example",
      DEPLOYMENT_MODE: "cloud",
      EMAIL_PROVIDER: "resend",
      RESEND_API_KEY: "re_fixture",
      RESEND_FROM: "Orka <invite@example.com>",
      SEND_EMAIL_HOOK_SECRET: "fixture",
    }),
  );
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const base = `http://127.0.0.1:${address.port}`;
  const call = async (
    user: string,
    path: string,
    input?: unknown,
    method = input === undefined ? "GET" : "POST",
  ) => {
    const response = await fetch(base + path, {
      method,
      headers: {
        Authorization: `Bearer ${user}`,
        "Content-Type": "application/json",
        "X-Orka-Governance": "1",
      },
      body: input === undefined ? undefined : JSON.stringify(input),
    });
    return { status: response.status, value: await response.json() };
  };
  const pending = async (user: string) => {
    const response = await call(user, "/v2/invites/pending");
    assert.equal(response.status, 200);
    return response.value.invites as Record<string, unknown>[];
  };
  try {
    assert.equal(
      (await (await fetch(base + "/v2/instance")).json()).invites.pending,
      1,
    );
    assert.equal(
      (
        await call(
          owner,
          "/v2/profile",
          { displayName: "Maya Chen", source: "user" },
          "PUT",
        )
      ).status,
      200,
    );
    const web = await store.createProject(owner, "acme-web", true);
    const api = await store.createProject(owner, "Acme API", true);
    const archived = await store.createProject(owner, "old-site", true);
    const expired = await store.createProject(owner, "expired-site", true);
    for (const projectId of [web, api, archived, expired])
      assert.equal(
        (
          await call(owner, "/v2/invites", {
            projectId,
            email: "recipient@example.com",
          })
        ).status,
        200,
      );
    // A link invite carries no address, so it is never listed for anyone.
    assert.equal(
      (await call(owner, "/v2/invites", { projectId: web })).status,
      200,
    );
    await pool.query("update orka.projects set archived_at=now() where id=$1", [
      archived,
    ]);
    await pool.query(
      "update orka.invites set expires_at=now()-interval '1 minute' where project_id=$1",
      [expired],
    );

    const found = await pending(recipient);
    assert.deepEqual(
      found.map((invite) => invite.projectName),
      ["Acme API", "acme-web"],
    );
    assert.deepEqual(Object.keys(found[0]).sort(), [
      "expiresAt",
      "inviterName",
      "members",
      "projectId",
      "projectName",
    ]);
    assert.equal(found[1].projectId, web);
    assert.equal(found[1].inviterName, "Maya Chen");
    assert.equal(found[1].members, 1);
    assert.ok(Date.parse(String(found[1].expiresAt)) > Date.now());
    assert.deepEqual(await pending(stranger), []);
    assert.deepEqual(await pending(owner), []);

    verified = false;
    assert.deepEqual(await pending(recipient), []);
    const unverified = await call(recipient, "/v2/invites/accept", {
      projectId: web,
    });
    assert.equal(unverified.status, 403);
    verified = true;

    for (const projectId of [archived, expired, randomUUID()])
      assert.equal(
        (await call(recipient, "/v2/invites/accept", { projectId })).status,
        400,
      );
    assert.equal(
      (await call(stranger, "/v2/invites/accept", { projectId: web })).status,
      400,
    );
    assert.equal(
      (await call(recipient, "/v2/invites/accept", { projectId: "web" }))
        .status,
      400,
    );

    const joined = await call(recipient, "/v2/invites/accept", {
      projectId: web,
    });
    assert.equal(joined.status, 200);
    assert.deepEqual(joined.value, { id: web });
    assert.equal(
      (
        await pool.query(
          "select role from orka.members where project_id=$1 and user_id=$2",
          [web, recipient],
        )
      ).rows[0].role,
      "member",
    );
    assert.equal(
      (
        await pool.query(
          "select count(*)::int as count from orka.invites where project_id=$1 and email='recipient@example.com'",
          [web],
        )
      ).rows[0].count,
      0,
    );
    // The link invite for the same project is untouched.
    assert.equal(
      (
        await pool.query(
          "select count(*)::int as count from orka.invites where project_id=$1 and email is null",
          [web],
        )
      ).rows[0].count,
      1,
    );
    assert.deepEqual(
      (await pending(recipient)).map((invite) => invite.projectName),
      ["Acme API"],
    );
    assert.equal(
      (await call(recipient, "/v2/invites/accept", { projectId: web })).status,
      400,
    );
    assert.equal((await pending(recipient))[0].members, 1);
  } finally {
    await new Promise<void>((resolve) => server.close(() => resolve()));
    await new Promise<void>((resolve) => provider.close(() => resolve()));
    for (const key of ["RESEND_API_KEY", "RESEND_FROM", "RESEND_API_URL"]) {
      if (previous[key] === undefined) delete process.env[key];
      else process.env[key] = previous[key];
    }
    await pool.end();
  }
});
