import assert from "node:assert/strict";
import { execFileSync, spawn, type ChildProcess } from "node:child_process";
import { generateKeyPairSync, randomUUID, sign } from "node:crypto";
import { once } from "node:events";
import { mkdtemp, rm } from "node:fs/promises";
import { createServer, type Server } from "node:http";
import { tmpdir } from "node:os";
import { join } from "node:path";
import test from "node:test";
import { setTimeout as delay } from "node:timers/promises";
import { Pool } from "pg";

async function listen(server: Server) {
  await new Promise<void>((resolve) => server.listen(0, "127.0.0.1", resolve));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  return address.port;
}

await test(
  "managed desktop approval keeps draft, test and public audiences isolated",
  {
    timeout: 90_000,
  },
  async () => {
    const directory = await mkdtemp(join(tmpdir(), "orka-desktop-rollout-"));
    const keyPair = generateKeyPairSync("ed25519");
    const dashboardKey = "local-dashboard-fixture-bridge-key";
    const administrator = randomUUID();
    const tester = randomUUID();
    const member = randomUUID();
    const accounts = new Map<string, { email: string; verified: boolean }>([
      [administrator, { email: "Owner@Example.com", verified: true }],
      [tester, { email: "Tester@Example.test", verified: true }],
      [member, { email: "member@example.test", verified: true }],
    ]);
    const auth = createServer((request, response) => {
      const token = request.headers.authorization?.slice(7) ?? "";
      const account = accounts.get(token);
      if (request.url !== "/user" || !account) {
        response.writeHead(401).end();
        return;
      }
      response.setHeader("Content-Type", "application/json");
      response.end(
        JSON.stringify({
          id: token,
          email: account.email,
          email_confirmed_at: account.verified ? "2026-01-01T00:00:00Z" : null,
          user_metadata: { email: "owner@example.com", role: "super_admin" },
        }),
      );
    });
    let native: ChildProcess | undefined;
    try {
      const binary = join(directory, "orka-managed");
      // Orka Cloud's build sets the Dashboard owner; this one uses a placeholder.
      const server = "github.com/whysosaket/orka-api/internal/server";
      execFileSync("go", [
        "build",
        "-buildvcs=false",
        `-ldflags=-X ${server}.Edition=managed -X ${server}.managedAdminEmail=owner@example.com`,
        "-o",
        binary,
        "./cmd/orka-server",
      ]);
      const authPort = await listen(auth);
      const reserved = createServer();
      const port = await listen(reserved);
      await new Promise<void>((resolve) => reserved.close(() => resolve()));
      const base = `http://127.0.0.1:${port}`;
      native = spawn(binary, ["serve"], {
        env: {
          PATH: process.env.PATH,
          DATABASE_URL: process.env.DATABASE_URL,
          BLOB_ROOT: join(directory, "blobs"),
          AUTH_URL: `http://127.0.0.1:${authPort}`,
          PUBLIC_URL: base,
          DASHBOARD_URL: "http://127.0.0.1:3189",
          DASHBOARD_PROXY_SECRET: dashboardKey,
          PORT: String(port),
          MEMORY_JEV_ENABLED: "false",
          ORKA_DESKTOP_UPDATE_PUBLIC_KEY: keyPair.publicKey
            .export({ format: "der", type: "spki" })
            .subarray(-32)
            .toString("base64"),
          RESEND_API_KEY: "fixture",
          RESEND_FROM: "fixture@example.test",
          SEND_EMAIL_HOOK_SECRET: "fixture",
        },
        stdio: ["ignore", "ignore", "pipe"],
      });
      let log = "";
      native.stderr?.on("data", (chunk) => {
        log += String(chunk);
      });
      const deadline = Date.now() + 10_000;
      for (;;) {
        assert.equal(native.exitCode, null, log);
        try {
          if ((await fetch(`${base}/health`)).ok) break;
        } catch {
          /* Wait for the listener. */
        }
        assert.ok(Date.now() < deadline, `startup timed out: ${log}`);
        await delay(25);
      }
      execFileSync(
        "go",
        [
          "test",
          "-tags",
          "orka_managed",
          "-count=1",
          "-run",
          "^(TestDesktopUpdatePublicFeedObservation|TestManagedDashboardHealthAccess)$",
          "./internal/server",
        ],
        {
          env: {
            ...process.env,
            ORKA_TEST_DESKTOP_FEED_DATABASE_URL: process.env.DATABASE_URL,
            ORKA_TEST_HEALTH_DATABASE_URL: process.env.DATABASE_URL,
          },
        },
      );

      const path = "/v2/desktop-updates";
      const adminPath = "/internal/dashboard" + path + "/admin";
      const request = async (
        path: string,
        token?: string,
        bridge?: string,
        body?: object,
      ) => {
        const response = await fetch(base + path, {
          method: body ? "POST" : "GET",
          headers: {
            ...(token ? { Authorization: `Bearer ${token}` } : {}),
            ...(bridge ? { "X-Orka-Dashboard-Key": bridge } : {}),
            ...(body ? { "Content-Type": "application/json" } : {}),
          },
          body: body ? JSON.stringify(body) : undefined,
        });
        assert.equal(response.headers.get("cache-control"), "no-store");
        return { status: response.status, body: await response.json() };
      };
      const admin = (body?: object) =>
        request(adminPath, administrator, dashboardKey, body);
      const details = () =>
        request(adminPath + "?publication=1", administrator, dashboardKey);
      const update = (revision: number, action: string, fields = {}) =>
        admin({ revision, action, ...fields });
      const manifest = (
        version: string,
        url = `https://github.com/quaylabshq/orka/releases/download/v${version}/Orka-update.zip`,
      ) => {
        const payload = Buffer.from(
          JSON.stringify({
            schema: 1,
            purpose: "orka-desktop-rollout",
            release: {
              version,
              url,
              notes: "Release notes",
              sha256: "a".repeat(64),
              size: 1000,
              architectures: ["arm64", "x86_64"],
              minimumMacOS: "12.0.0",
              dataEpoch: 3,
            },
          }),
        );
        return {
          payload: payload.toString("base64"),
          signature: sign(null, payload, keyPair.privateKey).toString("base64"),
        };
      };
      const first = manifest("1.2.9");
      const none = { status: 200, body: { manifest: null } };
      const early = {
        status: 200,
        body: { manifest: first, audience: "early", version: "1.2.9" },
      };
      const publiclyApproved = {
        status: 200,
        body: { manifest: first, audience: "public", version: "1.2.9" },
      };

      assert.equal(
        (await request(path + "/admin", administrator, dashboardKey)).status,
        404,
      );
      assert.equal(
        (await request(adminPath, administrator, "wrong-key")).status,
        404,
      );
      assert.equal(
        (await request(adminPath, undefined, dashboardKey)).status,
        401,
      );
      assert.equal(
        (await request(adminPath, member, dashboardKey)).status,
        403,
      );
      assert.equal(
        (
          await request(adminPath, member, dashboardKey, {
            revision: 0,
            action: "stage",
            manifest: first,
          })
        ).status,
        403,
      );
      accounts.get(administrator)!.verified = false;
      assert.equal((await admin()).status, 403);
      accounts.get(administrator)!.verified = true;
      assert.deepEqual(await admin(), {
        status: 200,
        body: { revision: 0, current: null, audit: [] },
      });
      assert.deepEqual((await details()).body.recentTesters, []);
      assert.equal(
        (await request(adminPath + "?publication=1", member, dashboardKey))
          .status,
        403,
      );
      assert.equal(
        (
          await request(
            path + "/automation/stage",
            administrator,
            undefined,
            first,
          )
        ).status,
        401,
      );
      assert.deepEqual(await request(path), none);

      assert.equal(
        (await update(0, "stage", { manifest: { ...first, signature: "bad" } }))
          .status,
        400,
      );
      assert.equal(
        (
          await update(0, "stage", {
            manifest: manifest("1.2.9", "https://example.test/archive.zip"),
          })
        ).status,
        400,
      );
      assert.equal(
        (await update(0, "stage", { manifest: first })).body.current.status,
        "draft",
      );
      assert.deepEqual(await request(path, tester), none);
      assert.equal((await update(1, "early")).status, 409);
      assert.equal(
        (await update(1, "allowlist", { allowlist: ["not an email"] })).status,
        400,
      );

      const concurrent = await Promise.all([
        update(1, "allowlist", {
          allowlist: [" Tester@Example.test ", "tester@example.test"],
        }),
        update(1, "allowlist", {
          allowlist: [" Tester@Example.test ", "tester@example.test"],
        }),
      ]);
      assert.deepEqual(
        concurrent.map((result) => result.status).sort(),
        [200, 409],
      );
      assert.deepEqual(
        concurrent.find((result) => result.status === 200)?.body.current
          .allowlist,
        ["tester@example.test"],
      );
      assert.deepEqual((await details()).body.recentTesters, [
        "tester@example.test",
      ]);
      assert.equal(
        concurrent.find((result) => result.status === 409)?.body.code,
        "desktop_update_conflict",
      );
      assert.equal((await update(2, "early")).body.current.status, "early");
      assert.deepEqual(await request(path, tester), early);
      assert.deepEqual(
        await request(path + "?installedVersion=1.2.8", tester),
        early,
      );
      assert.deepEqual(
        await request(path + "?installedVersion=1.2.9", tester),
        none,
      );
      assert.deepEqual(await request(path, member), none);
      assert.deepEqual(await request(path), none);
      assert.deepEqual(await request(path + "?approved=1", tester), none);
      accounts.get(tester)!.verified = false;
      assert.deepEqual(await request(path, tester), none);
      accounts.get(tester)!.verified = true;
      assert.equal(
        (await update(3, "allowlist", { allowlist: [] })).status,
        409,
      );

      assert.equal((await update(3, "pause")).body.current.status, "paused");
      assert.deepEqual(await request(path, tester), none);
      const approval = await update(4, "public");
      assert.equal(approval.body.current.status, "public");
      assert.deepEqual(approval.body.publication, {
        state: "unavailable",
        approvedVersion: "1.2.9",
        liveVersion: null,
        runUrl: null,
        canRetry: false,
        automationEnabled: false,
      });
      assert.deepEqual(
        (
          await request(
            adminPath + "?publication=1",
            administrator,
            dashboardKey,
          )
        ).body.publication,
        approval.body.publication,
      );
      assert.deepEqual(await request(path), publiclyApproved);
      assert.deepEqual(await request(path + "?approved=1"), publiclyApproved);
      assert.deepEqual(await request(path + "?installedVersion=1.2.10"), none);
      for (const input of [
        "",
        "%",
        "v1.2.8",
        "1.02.8",
        "1.2.8&installedVersion=1.2.9",
      ]) {
        assert.equal(
          (await request(path + "?installedVersion=" + input)).status,
          400,
        );
      }
      assert.equal((await update(5, "pause")).status, 409);
      assert.equal((await update(5, "stage", { manifest: first })).status, 409);
      assert.equal(
        (await update(5, "stage", { manifest: manifest("1.2.10") })).body
          .current.status,
        "draft",
      );
      assert.deepEqual(await request(path, tester), publiclyApproved);
      assert.deepEqual(
        (await admin()).body.audit.map(
          (entry: { action: string }) => entry.action,
        ),
        ["stage", "public", "pause", "early", "allowlist", "stage"],
      );

      const pool = new Pool({ connectionString: process.env.DATABASE_URL });
      try {
        // Model two workflow drafts that arrived out of version order.
        await pool.query(
          `insert into orka.desktop_update_releases
             (version, staged_revision, notes, sha256, manifest, status)
           values ($1, 7, 'Release notes', $3, $4, 'draft'),
                  ($2, 8, 'Release notes', $3, $5, 'draft')`,
          [
            "1.2.12",
            "1.2.11",
            "a".repeat(64),
            manifest("1.2.12"),
            manifest("1.2.11"),
          ],
        );
        await pool.query(
          "update orka.desktop_update_control set revision = 8 where singleton",
        );
        for (const [version, revision] of [
          ["1.2.11", 8],
          ["1.2.12", 10],
        ] as const) {
          assert.equal(
            (await update(revision, "activate-draft", { version })).body.current
              .version,
            version,
          );
          assert.equal((await update(revision + 1, "public")).status, 200);
        }
        const olderOffer = await pool.query(
          `select version from orka.desktop_update_releases
           where status = 'public' order by staged_revision desc limit 1`,
        );
        assert.equal(olderOffer.rows[0].version, "1.2.12");
        assert.deepEqual(await request(path), {
          status: 200,
          body: {
            manifest: manifest("1.2.12"),
            audience: "public",
            version: "1.2.12",
          },
        });
      } finally {
        await pool.end();
      }

      const candidate = await update(12, "stage", {
        manifest: manifest("1.2.13"),
      });
      assert.deepEqual(candidate.body.current.allowlist, []);
      assert.deepEqual(candidate.body.recentTesters, ["tester@example.test"]);
      const save = (revision: number, allowlist: string[]) =>
        update(revision, "allowlist", { allowlist });
      const remembered = [
        "keep@example.test",
        "member@example.test",
        "tester@example.test",
      ];
      assert.deepEqual(
        (await save(13, [" MEMBER@example.test ", "keep@example.test"])).body
          .recentTesters,
        remembered,
      );
      assert.equal((await update(14, "early")).status, 200);
      assert.equal((await request(path, tester)).body.audience, "public");
      assert.deepEqual(
        (await save(15, ["member@example.test"])).body.recentTesters,
        remembered,
      );
      const unchanged = await save(16, [" MEMBER@example.test "]);
      assert.equal(unchanged.body.revision, 16);
      assert.deepEqual(unchanged.body.recentTesters, remembered);
      assert.equal((await save(15, ["stale@example.test"])).status, 409);
      assert.deepEqual(
        (await save(16, ["member@example.test", "TESTER@example.test"])).body
          .recentTesters,
        ["tester@example.test", "keep@example.test", "member@example.test"],
      );
      const added = Array.from(
        { length: 52 },
        (_, index) => `new-${String(index).padStart(2, "0")}@example.test`,
      );
      assert.deepEqual(
        (
          await save(17, [
            "member@example.test",
            "tester@example.test",
            ...added,
          ])
        ).body.recentTesters,
        added.slice(0, 50),
      );
      assert.deepEqual(
        (await details()).body.recentTesters,
        added.slice(0, 50),
      );
      assert.equal("recentTesters" in (await admin()).body, false);
      const testerOffer = await request(path, tester);
      assert.equal(testerOffer.body.audience, "early");
      assert.equal("recentTesters" in testerOffer.body, false);

      const accessPath = "/internal/dashboard/v2/dashboard/access";
      const access = (token: string, people = false) =>
        request(accessPath + (people ? "?people=1" : ""), token, dashboardKey);
      const permissions = (
        releases = "none",
        health = "none",
        manage = "none",
        metrics = "none",
      ) => ({ releases, health, manage, metrics });
      const grant = (
        token: string,
        revision: number,
        email: string,
        scopes = permissions(),
      ) =>
        request(accessPath, token, dashboardKey, {
          revision,
          email,
          permissions: scopes,
        });
      assert.equal(
        (await request("/v2/dashboard/access", administrator, dashboardKey))
          .status,
        404,
      );
      assert.equal(
        (await request(accessPath, administrator, "wrong-key")).status,
        404,
      );
      assert.equal(
        (await request(accessPath, undefined, dashboardKey)).status,
        401,
      );
      assert.deepEqual(await access(member), {
        status: 200,
        body: {
          permissions: permissions(),
          owner: false,
          available: { releases: true, health: false, metrics: false },
        },
      });
      assert.equal((await access(member, true)).status, 403);
      const owner = (await access(administrator, true)).body;
      assert.equal(owner.revision, 0);
      assert.deepEqual(owner.people, [
        {
          email: "owner@example.com",
          permissions: permissions("manage", "manage", "manage", "view"),
          owner: true,
          editable: false,
        },
      ]);
      assert.equal(
        (await grant(administrator, 0, "OWNER@Example.com")).status,
        403,
      );
      assert.equal(
        (
          await grant(
            administrator,
            0,
            "unknown@example.test",
            permissions("admin"),
          )
        ).status,
        400,
      );

      const delegate = permissions("view", "none", "manage");
      const reader = permissions("manage", "view", "view");
      assert.equal(
        (await grant(administrator, 0, " TESTER@example.test ", delegate))
          .status,
        200,
      );
      assert.equal(
        (await grant(administrator, 1, "member@example.test", reader)).status,
        200,
      );
      assert.deepEqual((await access(tester)).body.permissions, delegate);
      assert.deepEqual(
        (await access(tester, true)).body.people.map(
          (person: { editable: boolean }) => person.editable,
        ),
        [false, false, false],
      );
      assert.ok(
        (await access(member, true)).body.people.every(
          (person: { editable: boolean }) => !person.editable,
        ),
      );
      assert.equal((await grant(member, 2, "new@example.test")).status, 403);
      assert.equal((await grant(tester, 2, "tester@example.test")).status, 403);
      assert.equal((await grant(tester, 2, "member@example.test")).status, 403);
      assert.equal(
        (await grant(tester, 2, "new@example.test", permissions("manage")))
          .status,
        403,
      );
      const grants = await Promise.all([
        grant(tester, 2, "new@example.test", permissions("view")),
        grant(tester, 2, "other@example.test", permissions("view")),
      ]);
      assert.deepEqual(grants.map(({ status }) => status).sort(), [200, 409]);
      assert.equal(
        grants.find(({ status }) => status === 409)?.body.code,
        "dashboard_access_conflict",
      );
      const grantedEmail = grants
        .find(({ status }) => status === 200)
        ?.body.people.find(
          (person: { editable: boolean }) => person.editable,
        )?.email;
      assert.ok(grantedEmail);
      assert.equal((await grant(tester, 3, grantedEmail)).body.revision, 4);

      const releaseDetails = (token: string) =>
        request(adminPath + "?publication=1", token, dashboardKey);
      const viewer = await releaseDetails(tester);
      assert.equal(viewer.status, 200);
      assert.equal(viewer.body.canManage, false);
      assert.equal("recentTesters" in viewer.body, false);
      assert.equal(
        (
          await request(adminPath, tester, dashboardKey, {
            revision: 18,
            action: "pause",
          })
        ).status,
        403,
      );
      assert.equal((await releaseDetails(member)).body.canManage, true);
      const pause = await request(adminPath, member, dashboardKey, {
        revision: 18,
        action: "pause",
      });
      assert.equal(pause.status, 200);
      assert.equal(pause.body.canManage, true);
      assert.equal(pause.body.current.status, "paused");
      assert.equal(
        (
          await request(
            "/internal/dashboard/v2/health/admin?access=1",
            member,
            dashboardKey,
          )
        ).status,
        404,
      );

      accounts.get(member)!.verified = false;
      assert.deepEqual((await access(member)).body.permissions, permissions());
      assert.equal((await releaseDetails(member)).status, 403);
      accounts.get(member)!.verified = true;
      assert.equal(
        (await grant(administrator, 4, "member@example.test")).body.revision,
        5,
      );
      assert.deepEqual((await access(member)).body.permissions, permissions());
      assert.equal((await access(member, true)).status, 403);
      assert.equal((await releaseDetails(member)).status, 403);
    } finally {
      if (native && native.exitCode === null) {
        native.kill("SIGTERM");
        await once(native, "exit");
      }
      auth.closeAllConnections();
      await new Promise<void>((resolve) => auth.close(() => resolve()));
      await rm(directory, { recursive: true, force: true });
    }
  },
);
