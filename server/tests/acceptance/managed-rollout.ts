import assert from "node:assert/strict";
import { execFile, spawn } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { once } from "node:events";
import { mkdir, readFile, writeFile } from "node:fs/promises";
import { join, resolve } from "node:path";
import { setTimeout as delay } from "node:timers/promises";
import { promisify } from "node:util";
import { reserveImagePorts } from "./image-ports.js";

type Session = { access_token: string; refresh_token: string };
type ImageFixture = {
  root: string;
  projectName: string;
  envFile: string;
  composeFiles: string[];
  session: Session;
  trafficKey: string;
};

const exec = promisify(execFile);

async function waitFor(ready: () => Promise<boolean>, message: string) {
  const deadline = Date.now() + 30_000;
  while (Date.now() < deadline) {
    if (await ready()) return;
    await delay(150);
  }
  assert.fail(message);
}

export async function checkManagedRollout(fixture: ImageFixture) {
  const ports = await reserveImagePorts();
  const origin = `http://127.0.0.1:${ports.port}`;
  const routeDir = join(fixture.root, "routes");
  const liveRoute = join(routeDir, "Caddyfile");
  const candidateRoute = join(routeDir, "Candidatefile");
  const fixtureOverlay = join(fixture.root, "rollout-fixture.yml");
  const candidate = fixture.projectName + "-candidate";
  const env = {
    ...process.env,
    COMPOSE_PROJECT_NAME: fixture.projectName,
    COMPOSE_ENV_FILES: fixture.envFile,
    COMPOSE_FILE: [
      ...fixture.composeFiles,
      resolve("deploy/cloud/rollout.yml"),
      fixtureOverlay,
    ].join(":"),
    ORKA_ROUTES_DIR: routeDir,
  };
  const run = async (file: string, ...args: string[]) =>
    (await exec(file, args, { env, timeout: 120_000 })).stdout.trim();
  const compose = (...args: string[]) => run("docker", "compose", ...args);
  const routing = (...args: string[]) =>
    run(
      "bash",
      "-c",
      'source "$1"; shift; "$@"',
      "managed-rollout-fixture",
      resolve("scripts/managed/deploy-routing.sh"),
      ...args,
    );
  const render = (file: string, upstream: string) =>
    routing(
      "write_route",
      resolve("deploy/ec2/Caddyfile"),
      resolve("deploy/cloud/Caddyfile"),
      file,
      upstream,
    );
  const switchRoute = () =>
    routing(
      "switch_route",
      routeDir,
      process.execPath,
      "--input-type=module",
      "-e",
      `import assert from 'node:assert/strict';
       const origin = process.argv[1];
       const signal = AbortSignal.timeout(5000);
       const health = await fetch(origin + '/health', { signal });
       assert.equal(health.status, 200);
       assert.equal((await health.json()).ok, true);
       const instance = await fetch(origin + '/v2/instance', { signal });
       assert.equal(instance.status, 200);
       assert.equal((await instance.json()).mode, 'cloud');`,
      origin,
    );
  const dockerStatus = (name: string, format = "{{.State.Health.Status}}") =>
    run("docker", "inspect", "--format", format, name);
  const startCandidate = (...overrides: string[]) =>
    compose(
      "run",
      "-d",
      "-T",
      "--no-deps",
      "--pull",
      "never",
      "--name",
      candidate,
      ...overrides,
      "api",
    );
  const psql = [
    "exec",
    "-T",
    "db",
    "psql",
    "-XqAt",
    "-U",
    "postgres",
    "-d",
    "orka",
    "-v",
    "ON_ERROR_STOP=1",
  ];
  const sql = (query: string) => compose(...psql, "-c", query);
  let session = fixture.session;
  const request = async (path: string, options?: RequestInit) => {
    const response = await fetch(origin + path, {
      ...options,
      headers: {
        Authorization: `Bearer ${session.access_token}`,
        "X-Orka-Governance": "1",
        ...options?.headers,
      },
      signal: AbortSignal.timeout(15_000),
    });
    const content = await response.text();
    assert.equal(response.status, 200, `${path}: ${content}`);
    return content;
  };
  const post = (path: string, input: object) =>
    request(path, {
      method: "POST",
      headers: { "Content-Type": "application/json" },
      body: JSON.stringify(input),
    });
  const refresh = async () => {
    session = JSON.parse(
      await post("/auth/token?grant_type=refresh_token", {
        refresh_token: session.refresh_token,
      }),
    ) as Session;
    assert.ok(session.access_token && session.refresh_token);
  };
  const instance = async (repos: number) =>
    assert.equal(
      JSON.parse(await request("/v2/instance")).repositories.github,
      repos,
    );

  try {
    await mkdir(routeDir);
    await writeFile(
      fixtureOverlay,
      `services:\n  caddy:\n    environment:\n      DOMAIN: http://127.0.0.1\n    ports: !override ["127.0.0.1:${ports.port}:80"]\n    healthcheck:\n      interval: 1s\n`,
    );
    const originalContainer = (
      await run(
        "docker",
        "inspect",
        "--format",
        "{{.Name}}",
        await compose("ps", "-q", "api"),
      )
    ).slice(1);
    await render(liveRoute, originalContainer);
    await compose("up", "-d", "--no-deps", "--wait", "caddy");
    await instance(1);
    const project = JSON.parse(
      await post("/v2/projects", { name: "Rollout traffic" }),
    ).id as string;
    const sourceId = randomUUID();
    const deviceId = randomUUID();
    await post("/v2/projects/sources", {
      projectId: project,
      sources: [{ id: sourceId, name: "Rollout" }],
    });
    await post("/v2/devices", { id: deviceId, name: "Rollout Mac" });
    const pull = async () => {
      const resources = new Set<string>();
      let cursor = 0;
      for (;;) {
        const result = JSON.parse(
          await request(
            `/v2/sync/pull?projectId=${project}&governance=1&cursor=${cursor}`,
          ),
        ) as {
          events: { resource: { resourceId: string } }[];
          cursor: number;
          hasMore: boolean;
        };
        for (const { resource } of result.events)
          resources.add(resource.resourceId);
        if (!result.hasMore) return resources;
        assert.ok(result.cursor > cursor);
        cursor = result.cursor;
      }
    };
    function blob(projectId: string) {
      const body = `Rollout sync ${randomUUID()}\n`;
      const hash = createHash("sha256").update(body).digest("hex");
      return { body, hash, path: `/v2/blobs/${projectId}/${hash}` };
    }
    const acknowledged: { resourceId: string; path: string; body: string }[] =
      [];
    const probe = async () => {
      const { body, hash, path } = blob(project);
      const resourceId = randomUUID();
      await request(path, { method: "PUT", body });
      await post("/v2/sync/push", {
        version: 2,
        id: randomUUID(),
        projectId: project,
        deviceId,
        baseRevision: 0,
        resource: {
          resourceId,
          sourceId,
          kind: "memory",
          source: "shared",
          logicalPath: `instructions/${resourceId}/AGENTS.md`,
          title: "Rollout sync",
          files: [
            {
              path: "content.md",
              hash,
              size: Buffer.byteLength(body),
              executable: false,
            },
          ],
          deleted: false,
        },
      });
      acknowledged.push({ resourceId, path, body });
      assert.ok((await pull()).has(resourceId));
      assert.equal(await request(path), body);
    };
    async function withTraffic(action: () => Promise<void>) {
      await probe();
      let finished = false;
      const traffic = (async () => {
        while (!finished) {
          await probe();
          await delay(75);
        }
      })();
      void traffic.catch(() => {});
      try {
        await action();
      } finally {
        finished = true;
        await traffic;
      }
      await probe();
    }

    await withTraffic(async () => {
      const original = await readFile(liveRoute, "utf8");
      await writeFile(
        candidateRoute,
        "{$DOMAIN} {\n  unknown-caddy-directive\n}\n",
      );
      await assert.rejects(switchRoute);
      assert.equal(await readFile(liveRoute, "utf8"), original);
      await instance(1);

      await startCandidate("-e", "ORKA_MANAGED_MIGRATIONS=invalid");
      await waitFor(
        async () =>
          (await dockerStatus(candidate, "{{.State.ExitCode}}")) === "1",
        "Misconfigured candidate failed to exit",
      );
      assert.equal(await readFile(liveRoute, "utf8"), original);
      await instance(1);
      await run("docker", "rm", "-f", candidate);

      await compose(
        "run",
        "--rm",
        "--no-deps",
        "api",
        "orka-server",
        "migrate",
      );
      await startCandidate("-e", "GITHUB_REPOS_ENABLED=false");
      await waitFor(
        async () => (await dockerStatus(candidate)) === "healthy",
        "Candidate never became healthy",
      );
      await run("docker", "exec", candidate, "orka-server", "verify-candidate");
      await render(candidateRoute, candidate);
      // Hold a real upload inside the current API using a row lock on a
      // separate project. The traffic probe continues against its own project.
      const heldProject = JSON.parse(
        await post("/v2/projects", { name: "In-flight upload" }),
      ).id as string;
      assert.match(heldProject, /^[\da-f-]+$/u);
      const row = `select id from orka.projects where id='${heldProject}' for update`;
      const locker = spawn("docker", ["compose", ...psql], {
        env,
        stdio: ["pipe", "ignore", "inherit"],
      });
      const closed = once(locker, "close");
      void closed.catch(() => {});
      const held = blob(heldProject);
      let upload: Promise<string> | undefined;
      let retirement: Promise<string> | undefined;
      try {
        locker.stdin.write(`begin;\n${row};\n`);
        await waitFor(
          async () =>
            (await sql(
              `select count(*) from pg_stat_activity where state='idle in transaction' and query like '%${heldProject}%'`,
            )) === "1",
          "Project row lock was never acquired",
        );
        upload = request(held.path, { method: "PUT", body: held.body });
        void upload.catch(() => {});
        await waitFor(
          async () =>
            (await sql(
              "select count(*) from pg_stat_activity where wait_event_type='Lock' and query like '%orka.projects where id=$1 for share%'",
            )) === "1",
          "Upload was never in flight on the original API",
        );
        await switchRoute();
        await instance(0);
        retirement = run("docker", "stop", "--time", "45", originalContainer);
        void retirement.catch(() => {});
        await waitFor(async () => {
          try {
            await run(
              "docker",
              "exec",
              originalContainer,
              "orka-server",
              "healthcheck",
            );
            return false;
          } catch {
            return true;
          }
        }, "Original API still accepts connections after retirement began");
      } finally {
        locker.stdin.end("rollback;\n");
        const [status] = await closed;
        assert.equal(status, 0);
      }
      assert.ok(upload);
      assert.equal(JSON.parse(await upload).hash, held.hash);
      await retirement;
      assert.equal(await request(held.path), held.body);
      await compose(
        "exec",
        "-T",
        "-e",
        `MONITOR_KEY=${fixture.trafficKey}`,
        "mail",
        "node",
        "--input-type=module",
        "-e",
        `import assert from "node:assert/strict";
         assert.equal((await fetch("http://api:8080/health")).status, 200);
         const emailTemplate = await fetch("http://api:8080/email-template");
         assert.equal(emailTemplate.status, 200);
         assert.match(await emailTemplate.text(), /ConfirmationURL/);
         assert.equal((await fetch("http://api:8080/v2/instance")).status, 404);
         const metrics = await fetch("http://api:8082/traffic", {
           headers: { Authorization: "Bearer " + process.env.MONITOR_KEY },
         });
         assert.equal(metrics.status, 200);`,
      );
      await refresh();
    });

    // Restarting Caddy intentionally interrupts this disposable fixture.
    // Only the persisted, accepted route can restore the candidate here.
    await compose("restart", "caddy");
    await waitFor(async () => {
      try {
        await instance(0);
        return true;
      } catch {
        return false;
      }
    }, "Caddy restart did not load the accepted candidate route");
    await run("docker", "start", originalContainer);
    await waitFor(
      async () => (await dockerStatus(originalContainer)) === "healthy",
      "Original API did not recover for the rollback test",
    );

    await withTraffic(async () => {
      const promoted = await readFile(liveRoute, "utf8");
      await render(candidateRoute, originalContainer);
      await assert.rejects(() => routing("switch_route", routeDir, "false"));
      assert.equal(await readFile(liveRoute, "utf8"), promoted);
      await instance(0);
      await render(candidateRoute, originalContainer);
      await switchRoute();
      await instance(1);
      await refresh();
    });
    const resources = await pull();
    for (const { resourceId, path, body } of acknowledged) {
      assert.ok(
        resources.has(resourceId),
        `Acknowledged resource ${resourceId} missing after rollback`,
      );
      assert.equal(await request(path), body);
    }

    // The managed route logs a request it can't proxy without the
    // credentials in its query, an invite's token or the dashboard's and
    // hosted MCP's keys, on the public site and on the private listener.
    await run("docker", "stop", "--time", "2", originalContainer);
    const credentials = [
      `/v2/artifacts/public?token=${randomUUID()}`,
      `/hosted-mcp/consent?transaction=${randomUUID()}`,
      // The API decodes parameter names, so these are the same credentials.
      `/v2/blobs/signed/${randomUUID()}/${"0".repeat(64)}?%75=${randomUUID()}&%65xp=${randomUUID()}&%73ig=${randomUUID()}`,
      `/v2/artifacts/public?%74oken=${randomUUID()}`,
      `/auth/callback?%63ode=${randomUUID()}`,
      `/hosted-mcp/consent?%74ransaction=${randomUUID()}`,
    ].map((path) => new URL(path, origin));
    const invite = randomBytes(24).toString("hex");
    const dashboardKey = randomUUID(),
      hostedKey = randomUUID();
    for (const url of [...credentials, new URL(`/join/${invite}`, origin)])
      assert.equal(
        (
          await fetch(url, {
            headers: { "X-Orka-Dashboard-Key": dashboardKey },
            signal: AbortSignal.timeout(15_000),
          })
        ).status,
        502,
      );
    await compose(
      "exec",
      "-T",
      "-e",
      `HOSTED_KEY=${hostedKey}`,
      "mail",
      "node",
      "--input-type=module",
      "-e",
      `import assert from "node:assert/strict";
       const response = await fetch("http://api:8080/_internal/hosted-mcp", {
         method: "POST",
         headers: { "X-Orka-Hosted-Mcp-Key": process.env.HOSTED_KEY },
       });
       assert.equal(response.status, 502);`,
    );
    const caddyLogs = await compose("logs", "--tail", "100", "caddy");
    assert.ok(
      caddyLogs.includes("/_internal/hosted-mcp"),
      "Caddy must log the private listener's 502",
    );
    for (const url of credentials) {
      assert.ok(caddyLogs.includes(url.pathname), `Caddy must log ${url}`);
      for (const value of url.searchParams.values())
        assert.ok(!caddyLogs.includes(value), "Caddy logged a credential");
    }
    assert.ok(caddyLogs.includes("/join/REDACTED"), "Caddy must log the join");
    assert.ok(!caddyLogs.includes(invite), "Caddy logged the invite's token");
    for (const key of [dashboardKey, hostedKey])
      assert.ok(!caddyLogs.includes(key), "Caddy logged a key");
    console.log(
      `Managed routing passed cutover, failed verification, restart and rollback with ${acknowledged.length} acknowledged sync writes and an in-flight upload.`,
    );
  } finally {
    await run("docker", "rm", "-f", candidate).catch(() => {});
    await compose("rm", "-sf", "caddy").catch(() => {});
    ports.release();
  }
}
