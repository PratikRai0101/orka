import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { createHash, randomBytes, randomUUID } from "node:crypto";
import { once } from "node:events";
import {
  appendFile,
  copyFile,
  mkdir,
  mkdtemp,
  readFile,
  readdir,
  rename,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { createServer } from "node:net";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { parseEnv } from "node:util";
import { legacyMigrationNames } from "../bridge/migrations.js";

const source = resolve(process.argv[2] ?? ".");
const expectedMigrationLedger = (
  await readdir(join(source, "packages/server-core/migrations"))
)
  .filter((name) => name.endsWith(".sql"))
  .sort()
  .join("\n");
const temporary = await mkdtemp(join(tmpdir(), "orka-readme-e2e-"));
const installation = join(temporary, "server");
const recovery = join(temporary, "recovery");
const operatorImage = process.env.ORKA_TEST_OPERATOR_IMAGE;
const operatorArchive = join(temporary, "operator.tar.gz");
const instances: { root: string; name: string }[] = [];
const environment = { ...process.env };
for (const key of Object.keys(environment))
  if (
    key.startsWith("COMPOSE_") ||
    key.startsWith("ORKA_") ||
    ["DOMAIN", "DATA_ROOT"].includes(key)
  )
    delete environment[key];

function run(root: string, command: string, args: string[], input?: Buffer) {
  const result = spawnSync(command, args, {
    cwd: root,
    env: environment,
    input,
    encoding: "utf8",
    maxBuffer: 8_000_000,
  });
  if (result.error || result.status !== 0)
    throw new Error(
      `${command} ${args[0]} failed: ${result.stderr?.slice(-3000) ?? result.error?.message}`,
    );
  return result.stdout;
}
const helper = (root: string, ...args: string[]) =>
  run(root, "sh", ["./orka-server", ...args]);
const compose = (root: string, args: string[], input?: Buffer) =>
  run(root, "docker", ["compose", "--env-file", ".env", ...args], input);
const migrationLedger = (root: string) =>
  compose(root, [
    "exec",
    "-T",
    "db",
    "psql",
    "-U",
    "postgres",
    "-d",
    "orka",
    "-At",
    "-c",
    "select name from orka.schema_migrations order by name",
  ]).trim();
async function availablePort() {
  const listener = createServer();
  listener.listen(0, "127.0.0.1");
  await once(listener, "listening");
  const address = listener.address();
  assert.ok(address && typeof address !== "string");
  await new Promise<void>((done, reject) =>
    listener.close((error) => (error ? reject(error) : done())),
  );
  return address.port;
}
async function copySnapshot(from: string, to: string) {
  const manifest = JSON.parse(
    await readFile(join(from, "source-manifest.json"), "utf8"),
  ) as { files: { path: string; sha256: string }[] };
  for (const file of manifest.files) {
    const bytes = await readFile(join(from, file.path));
    assert.equal(
      createHash("sha256").update(bytes).digest("hex"),
      file.sha256,
      `Changed source: ${file.path}`,
    );
    await mkdir(join(to, file.path, ".."), { recursive: true });
    await copyFile(join(from, file.path), join(to, file.path));
  }
  await copyFile(
    join(from, "source-manifest.json"),
    join(to, "source-manifest.json"),
  );
}
type Account = { email: string; password: string; service: string };
type Session = { access_token: string; refresh_token: string };
async function api(
  origin: string,
  path: string,
  input?: unknown,
  token?: string,
  expected = 200,
) {
  const response = await fetch(origin + path, {
    method: input === undefined ? "GET" : "POST",
    headers: {
      "Content-Type": "application/json",
      Connection: "close",
      "X-Orka-Governance": "1",
      ...(token ? { Authorization: `Bearer ${token}` } : {}),
    },
    body: input === undefined ? undefined : JSON.stringify(input),
    signal: AbortSignal.timeout(15000),
  });
  assert.equal(response.status, expected, `Unexpected status for ${path}`);
  return response;
}
const login = async (origin: string, account: Account) =>
  (await (
    await api(origin, "/auth/token?grant_type=password", {
      email: account.email,
      password: account.password,
    })
  ).json()) as Session;

// The consent page is a browser form. Redirects stay unfollowed to read them.
async function browser(
  origin: string,
  path: string,
  form?: [string, string][],
  cookie = "",
) {
  return fetch(origin + path, {
    method: form ? "POST" : "GET",
    redirect: "manual",
    headers: {
      Origin: origin,
      Connection: "close",
      ...(cookie ? { Cookie: cookie } : {}),
    },
    body: form ? new URLSearchParams(form) : undefined,
    signal: AbortSignal.timeout(15000),
  });
}

// Connects an agent through Hosted MCP's built-in consent page, approving the
// preselected access, and returns a function that calls a tool.
async function connectAgent(
  origin: string,
  account: Account,
  callback: string,
) {
  const { client_id: client } = (await (
    await api(
      origin,
      "/hosted-mcp/oauth/register",
      {
        client_name: "README agent",
        redirect_uris: [callback],
        token_endpoint_auth_method: "none",
      },
      undefined,
      201,
    )
  ).json()) as { client_id: string };
  const verifier = randomBytes(32).toString("base64url");
  const resource = origin + "/mcp/hosted";
  const authorization = await browser(
    origin,
    "/hosted-mcp/oauth/authorize?" +
      new URLSearchParams({
        client_id: client,
        redirect_uri: callback,
        response_type: "code",
        resource,
        state: "readme",
        code_challenge_method: "S256",
        code_challenge: createHash("sha256")
          .update(verifier)
          .digest("base64url"),
      }),
  );
  assert.equal(authorization.status, 303);
  const transaction = new URL(
    authorization.headers.get("location") ?? "",
  ).searchParams.get("transaction");
  assert.ok(transaction);
  const signIn = await browser(origin, "/hosted-mcp/consent", [
    ["transaction", transaction],
    ["action", "signin"],
    ["email", account.email],
    ["password", account.password],
  ]);
  assert.equal(signIn.status, 303);
  const cookie = signIn.headers
    .getSetCookie()
    .map((line) => line.split(";")[0])
    .join("; ");
  const page = await (
    await browser(
      origin,
      `/hosted-mcp/consent?transaction=${transaction}`,
      undefined,
      cookie,
    )
  ).text();
  const proof = /name="proof" value="([^"]+)"/.exec(page)?.[1];
  assert.ok(proof, "The consent page must ask for approval");
  const approval: [string, string][] = [
    ["transaction", transaction],
    ["proof", proof],
    ["action", "approve"],
  ];
  for (const [, name, value] of page.matchAll(
    /<input type="checkbox" name="([^"]+)" value="([^"]+)" checked>/g,
  ))
    approval.push([name, value]);
  assert.ok(
    approval.some(([name]) => name === "personalCloud"),
    "Consent must preselect the account's Only me items",
  );
  const approved = await browser(
    origin,
    "/hosted-mcp/consent",
    approval,
    cookie,
  );
  assert.equal(approved.status, 303);
  const code = new URL(approved.headers.get("location") ?? "").searchParams.get(
    "code",
  );
  assert.ok(code);
  const exchange = await fetch(origin + "/hosted-mcp/oauth/token", {
    method: "POST",
    headers: { Connection: "close" },
    body: new URLSearchParams({
      grant_type: "authorization_code",
      client_id: client,
      resource,
      code,
      code_verifier: verifier,
      redirect_uri: callback,
    }),
    signal: AbortSignal.timeout(15000),
  });
  assert.equal(exchange.status, 200);
  const { access_token: access } = (await exchange.json()) as {
    access_token: string;
  };
  return async (name: string, args: Record<string, unknown>) => {
    const response = await fetch(resource, {
      method: "POST",
      headers: {
        "Content-Type": "application/json",
        Authorization: `Bearer ${access}`,
        Connection: "close",
      },
      body: JSON.stringify({
        jsonrpc: "2.0",
        id: 1,
        method: "tools/call",
        params: { name, arguments: args },
      }),
      signal: AbortSignal.timeout(15000),
    });
    assert.equal(response.status, 200);
    const reply = (await response.json()) as {
      result?: { isError?: boolean; structuredContent?: unknown };
    };
    assert.ok(
      reply.result && !reply.result.isError,
      `${name} failed: ${JSON.stringify(reply)}`,
    );
    return reply.result.structuredContent as Record<string, unknown>;
  };
}

try {
  try {
    await stat(join(source, "source-manifest.json"));
    await copySnapshot(source, installation);
  } catch (error) {
    if ((error as NodeJS.ErrnoException).code !== "ENOENT") throw error;
    run(source, process.execPath, [
      "scripts/export-public-server.mjs",
      installation,
      "--candidate",
    ]);
  }
  if (operatorImage) {
    const snapshot = join(temporary, "source-snapshot");
    await rename(installation, snapshot);
    run(snapshot, process.execPath, [
      "scripts/release/package-operator.mjs",
      operatorImage,
      operatorArchive,
    ]);
    await mkdir(installation);
    run(snapshot, "tar", [
      "-xzf",
      operatorArchive,
      "--strip-components=1",
      "-C",
      installation,
    ]);
    assert.ok(!(await readdir(installation)).includes("packages"));
  }
  const readme = await readFile(join(installation, "README.md"), "utf8");
  assert.ok(
    readme.includes("sh ./orka-server setup --local --email"),
    "The README must document the tested setup command",
  );
  const port = await availablePort();
  console.log(
    "Testing the README setup from an isolated public source snapshot...",
  );
  const installationState = { root: installation, name: "" };
  instances.push(installationState);
  helper(
    installation,
    "setup",
    "--local",
    "--email",
    "owner@example.test",
    "--port",
    String(port),
  );
  const envPath = join(installation, ".env");
  const initialEnv = await readFile(envPath, "utf8");
  const config = parseEnv(initialEnv);
  const projectName = config.COMPOSE_PROJECT_NAME;
  assert.ok(projectName);
  installationState.name = projectName;
  const ownerPath = join(installation, ".runtime/accounts/owner.json");
  const ownerBytes = await readFile(ownerPath, "utf8");
  const owner = JSON.parse(helper(installation, "credentials")) as Account;
  let origin = `http://127.0.0.1:${port}`;
  assert.equal(owner.service, origin);
  assert.equal((await stat(ownerPath)).mode & 0o777, 0o600);
  assert.equal((await stat(envPath)).mode & 0o777, 0o600);
  helper(
    installation,
    "setup",
    "--local",
    "--email",
    owner.email,
    "--port",
    String(port),
  );
  assert.ok(
    (await readFile(envPath, "utf8")) === initialEnv,
    "Repeated setup must preserve secrets and project identity",
  );
  assert.ok(
    (await readFile(ownerPath, "utf8")) === ownerBytes,
    "Repeated setup must preserve the owner's password",
  );
  const changedPort = await availablePort();
  helper(
    installation,
    "setup",
    "--local",
    "--email",
    owner.email,
    "--port",
    String(changedPort),
  );
  origin = `http://127.0.0.1:${changedPort}`;
  const movedAccount = JSON.parse(
    helper(installation, "credentials"),
  ) as Account;
  assert.equal(movedAccount.service, origin);
  assert.ok(
    movedAccount.password === owner.password,
    "Changing the local port must keep the account password",
  );
  const changedConfig = parseEnv(await readFile(envPath, "utf8"));
  for (const key of [
    "POSTGRES_PASSWORD",
    "AUTH_DB_PASSWORD",
    "API_DB_PASSWORD",
    "JWT_SECRET",
    "COMPOSE_PROJECT_NAME",
  ])
    assert.ok(
      changedConfig[key] === config[key],
      `Changing the local port must preserve ${key}`,
    );
  helper(installation, "status");
  helper(installation, "doctor");
  assert.equal(migrationLedger(installation), expectedMigrationLedger);
  console.log(
    "Fresh setup, repeated setup, port changes and diagnostics passed.",
  );
  helper(installation, "user", "teammate@example.test");
  const accountFiles = await readdir(join(installation, ".runtime/accounts"));
  const teammateName = accountFiles.find((name) => name.startsWith("account-"));
  assert.ok(teammateName);
  const teammate = JSON.parse(
    await readFile(
      join(installation, ".runtime/accounts", teammateName),
      "utf8",
    ),
  ) as Account;
  const session = await login(origin, owner),
    member = await login(origin, teammate);
  const instance = (await (await api(origin, "/v2/instance")).json()) as {
    mode: string;
    auth: { password: boolean; github: boolean; magicLink: boolean };
  };
  assert.equal(instance.mode, "self-hosted");
  assert.equal(instance.auth.password, true);
  assert.equal(instance.auth.github, false);
  assert.equal(instance.auth.magicLink, false);
  await api(origin, "/v2/projects", undefined, undefined, 401);
  await api(origin, "/auth/admin/users", {}, undefined, 404);
  await api(origin, "/v2/desktop-updates", undefined, undefined, 404);
  const project = (await (
    await api(
      origin,
      "/v2/projects",
      { name: "README end-to-end", governance: 1 },
      session.access_token,
    )
  ).json()) as { id: string };
  const pullPath = `/v2/sync/pull?projectId=${project.id}&cursor=0&governance=1`;
  await api(origin, pullPath, undefined, member.access_token, 403);
  const sourceId = randomUUID(),
    deviceId = randomUUID();
  await api(
    origin,
    "/v2/projects/sources",
    { projectId: project.id, sources: [{ id: sourceId, name: "example" }] },
    session.access_token,
  );
  await api(
    origin,
    "/v2/devices",
    { id: deviceId, name: "README Mac" },
    session.access_token,
  );
  const text =
    "# Shared instructions\nUse the project's tests before publishing.\n";
  const hash = createHash("sha256").update(text).digest("hex");
  const blobPath = `/v2/blobs/${project.id}/${hash}`;
  const upload = await fetch(origin + blobPath, {
    method: "PUT",
    headers: {
      Authorization: `Bearer ${session.access_token}`,
      "X-Orka-Governance": "1",
      Connection: "close",
    },
    body: text,
  });
  assert.equal(upload.status, 200);
  const change = {
    version: 2,
    id: randomUUID(),
    projectId: project.id,
    deviceId,
    baseRevision: 0,
    resource: {
      resourceId: randomUUID(),
      sourceId,
      kind: "memory",
      source: "shared",
      logicalPath: "instructions/AGENTS.md",
      title: "Instructions",
      files: [
        {
          path: "content.md",
          hash,
          size: Buffer.byteLength(text),
          executable: false,
        },
      ],
      deleted: false,
    },
  };
  const receipt = await (
    await api(origin, "/v2/sync/push", change, session.access_token)
  ).json();
  assert.deepEqual(
    await (
      await api(origin, "/v2/sync/push", change, session.access_token)
    ).json(),
    receipt,
  );
  const invite = (await (
    await api(
      origin,
      "/v2/invites",
      { projectId: project.id },
      session.access_token,
    )
  ).json()) as { token: string };
  await api(origin, "/v2/join", { token: invite.token }, member.access_token);
  const verifyContent = async (base: string, token: string) => {
    const pulled = (await (
      await api(base, pullPath, undefined, token)
    ).json()) as { events: { resource: { resourceId: string } }[] };
    assert.ok(
      pulled.events.some(
        (event) => event.resource.resourceId === change.resource.resourceId,
      ),
    );
    const blob = await fetch(base + blobPath, {
      headers: {
        Authorization: `Bearer ${token}`,
        "X-Orka-Governance": "1",
        Connection: "close",
      },
    });
    assert.equal(blob.status, 200);
    assert.equal(await blob.text(), text);
  };
  await verifyContent(origin, member.access_token);
  console.log(
    "Two-account sign-in, invitation, governed sync and blob isolation passed.",
  );
  // The member downloads through a signed link, without a header. The API
  // signs with a key of its own, so the cold restart below ends the link.
  const fetchLink = (url: string) =>
    fetch(url, {
      headers: { Connection: "close" },
      signal: AbortSignal.timeout(15000),
    });
  const { blobLinks } = (await (await api(origin, "/v2/instance")).json()) as {
    blobLinks?: number;
  };
  assert.equal(blobLinks, 1);
  const signed = (await (
    await api(
      origin,
      "/v2/blobs/links",
      { projectId: project.id, hashes: [hash] },
      member.access_token,
    )
  ).json()) as { links: { url: string }[]; missing: string[] };
  assert.deepEqual(signed.missing, []);
  const memberLink = signed.links[0].url;
  const download = await fetchLink(memberLink);
  assert.equal(download.status, 200);
  assert.equal(await download.text(), text);
  // The cold restart below turns on Hosted MCP.
  const callback = "http://127.0.0.1:9/callback";
  await appendFile(
    envPath,
    `\nORKA_HOSTED_MCP_ENABLED=true\nORKA_HOSTED_MCP_REDIRECT_URIS=${callback}\n`,
  );
  helper(installation, "stop");
  helper(installation, "start");
  const refreshed = (await (
    await api(origin, "/auth/token?grant_type=refresh_token", {
      refresh_token: session.refresh_token,
    })
  ).json()) as Session;
  await verifyContent(origin, refreshed.access_token);
  console.log(
    "Cold restart, session refresh and persisted shared content passed.",
  );
  assert.equal((await fetchLink(memberLink)).status, 403);

  const capabilities = (await (
    await api(origin, "/v2/instance")
  ).json()) as Record<string, unknown>;
  for (const capability of [
    "privateCloud",
    "oneSpace",
    "itemCapture",
    "teamCompactSessions",
    "hostedMcp",
  ])
    assert.equal(capabilities[capability], 1, `${capability} is missing`);
  const onlyMe = {
    id: randomUUID(),
    kind: "memory",
    title: "Release checklist",
    projectId: project.id,
    content: { text: "Check the release notes before tagging.\n" },
  };
  const saved = (await (
    await api(origin, "/v2/cloud/private-items", onlyMe, refreshed.access_token)
  ).json()) as { revision: number };
  const tool = await connectAgent(origin, owner, callback);
  const listed = (await tool("search_resources", { projectId: project.id }))
    .items as { id: string; audience: string }[];
  assert.deepEqual(
    listed.map(({ id, audience }) => [id, audience]).sort(),
    [
      [change.resource.resourceId, "team"],
      [onlyMe.id, "personal"],
    ].sort(),
  );
  const read = await tool("read_project_resource", {
    audience: "personal",
    resourceId: onlyMe.id,
    expectedRevision: saved.revision,
  });
  assert.equal(read.text, onlyMe.content.text);
  assert.equal(read.audience, "personal");
  const verifyOnlyMe = async (base: string, token: string) => {
    const item = (await (
      await api(base, `/v2/cloud/private-items/${onlyMe.id}`, undefined, token)
    ).json()) as { content: { text: string }; projectId: string };
    assert.equal(item.content.text, onlyMe.content.text);
    assert.equal(item.projectId, project.id);
  };
  console.log(
    "Hosted MCP listed the team's item and the owner's Only me item together and read the Only me item.",
  );
  const backup = join(temporary, "verified-backup");
  helper(installation, "backup", backup);
  assert.equal((await stat(join(backup, "operator.env"))).mode & 0o777, 0o600);
  compose(installation, [
    "exec",
    "-T",
    "db",
    "psql",
    "-v",
    "ON_ERROR_STOP=1",
    "-U",
    "postgres",
    "-d",
    "orka",
    "-c",
    "delete from orka.schema_migrations; insert into orka.schema_migrations(name) values " +
      legacyMigrationNames.map((name) => `('${name}')`).join(","),
  ]);
  // An upgrade loads the release's Caddyfile into a running Caddy without
  // restarting it. Run Caddy for this installation on the previous release's
  // Caddyfile, which had no log filter. Git and tar replace a file with a new
  // one, which a running container's bind mount doesn't show.
  const caddyfile = join(installation, "deploy/ec2/Caddyfile");
  const released = await readFile(caddyfile, "utf8");
  const previous = released.replace(/^\{\n[\s\S]*?^\}\n\n/m, "");
  assert.ok(!previous.includes("log {") && previous.includes("reverse_proxy"));
  // Releases 0.7.22 to 0.7.33 shipped that file unchanged, so an archive
  // installation's upgrade may replace it.
  assert.ok(
    (await readFile(caddyfile + ".shipped", "utf8"))
      .split("\n")
      .includes(createHash("sha256").update(previous).digest("hex")),
    "The previous release's Caddyfile must be listed as shipped",
  );
  const replaceCaddyfile = async (content: string) => {
    await writeFile(caddyfile + ".next", content);
    await rename(caddyfile + ".next", caddyfile);
  };
  await replaceCaddyfile(previous);
  const caddyPort = await availablePort();
  const caddyOverride = join(temporary, "caddy.yml");
  await writeFile(
    caddyOverride,
    `services:\n  caddy:\n    environment:\n      DOMAIN: http://127.0.0.1\n    ports: !override ["127.0.0.1:${caddyPort}:80"]\n    healthcheck:\n      interval: 1s\n`,
  );
  const composeFiles = (
    parseEnv(await readFile(envPath, "utf8")).COMPOSE_FILE ?? ""
  )
    .split(":")
    .flatMap((file) => ["-f", file]);
  compose(installation, [
    ...composeFiles,
    "-f",
    caddyOverride,
    "up",
    "-d",
    "--no-deps",
    "--wait",
    "caddy",
  ]);
  const caddy = compose(installation, ["ps", "-q", "caddy"]).trim();
  const caddyStarted = () =>
    run(installation, "docker", [
      "inspect",
      "--format",
      "{{.State.StartedAt}}",
      caddy,
    ]).trim();
  const caddyLogging = () =>
    compose(installation, [
      "exec",
      "-T",
      "caddy",
      "wget",
      "-q",
      "-O",
      "-",
      "http://127.0.0.1:2019/config/logging",
    ]).trim();
  const started = caddyStarted();
  assert.equal(caddyLogging(), "null");
  assert.equal(
    (await fetch(`http://127.0.0.1:${caddyPort}/health`)).status,
    200,
  );
  // A checkout pulls the new file first. An archive installation keeps its
  // old one, and the upgrade takes the new one from the image.
  if (!operatorImage) await replaceCaddyfile(released);
  helper(installation, "upgrade", "--reset-ledger");
  assert.equal(migrationLedger(installation), expectedMigrationLedger);
  await verifyContent(origin, (await login(origin, owner)).access_token);
  await verifyOnlyMe(origin, (await login(origin, owner)).access_token);
  assert.equal(await readFile(caddyfile, "utf8"), released);
  assert.ok(
    !(await readdir(join(installation, "deploy/ec2"))).includes(
      "Caddyfile.new",
    ),
    "An unchanged Caddyfile needs no Caddyfile.new",
  );
  if (operatorImage) {
    // A later image-only upgrade knows this file from the image's list of
    // shipped Caddyfiles, or from upgrade's record of what it installed.
    assert.equal(
      run(installation, "docker", [
        "run",
        "--rm",
        "--entrypoint",
        "cat",
        operatorImage,
        "/usr/share/orka/Caddyfile.shipped",
      ]),
      await readFile(caddyfile + ".shipped", "utf8"),
    );
    assert.equal(
      await readFile(
        join(installation, ".runtime/installed-caddyfile.sha256"),
        "utf8",
      ),
      createHash("sha256").update(released).digest("hex") + "\n",
    );
  }
  assert.match(caddyLogging(), /"value":"\/join\/REDACTED"/);
  assert.equal(caddyStarted(), started, "The upgrade restarted Caddy");
  assert.equal(
    (await fetch(`http://127.0.0.1:${caddyPort}/health`)).status,
    200,
  );
  console.log(
    "README setup, repeated setup, credentials, teammate join, real sync, cold restart, verified backup and upgrade passed.",
  );

  if (operatorImage) {
    await mkdir(recovery);
    run(installation, "tar", [
      "-xzf",
      operatorArchive,
      "--strip-components=1",
      "-C",
      recovery,
    ]);
  } else await copySnapshot(installation, recovery);
  const recoveryPort = await availablePort();
  const recoveryName = `${projectName}-restore`;
  instances.push({ root: recovery, name: recoveryName });
  helper(
    recovery,
    "restore",
    backup,
    "--project",
    recoveryName,
    "--port",
    String(recoveryPort),
  );
  assert.equal(migrationLedger(recovery), expectedMigrationLedger);
  const recoveredOrigin = `http://127.0.0.1:${recoveryPort}`;
  await verifyContent(
    recoveredOrigin,
    (await login(recoveredOrigin, owner)).access_token,
  );
  await verifyContent(
    recoveredOrigin,
    (await login(recoveredOrigin, teammate)).access_token,
  );
  await verifyOnlyMe(
    recoveredOrigin,
    (await login(recoveredOrigin, owner)).access_token,
  );
  await api(
    recoveredOrigin,
    `/v2/cloud/private-items/${onlyMe.id}`,
    undefined,
    (await login(recoveredOrigin, teammate)).access_token,
    404,
  );
  console.log(
    "Full recovery into fresh Compose volumes passed: original accounts, memberships, instructions, Only me items and blobs restored.",
  );
} finally {
  for (const instance of instances.reverse()) {
    if (!instance.name) {
      try {
        instance.name =
          parseEnv(await readFile(join(instance.root, ".env"), "utf8"))
            .COMPOSE_PROJECT_NAME ?? "";
      } catch {
        continue;
      }
    }
    if (!/^orka-[a-f0-9]{8}(?:-restore)?$/.test(instance.name)) continue;
    spawnSync(
      "docker",
      [
        "compose",
        "--env-file",
        ".env",
        "-p",
        instance.name,
        "down",
        "--volumes",
        "--remove-orphans",
      ],
      { cwd: instance.root, env: environment, stdio: "ignore" },
    );
    spawnSync("docker", ["image", "rm", `orka-server:${instance.name}`], {
      stdio: "ignore",
    });
  }
  await rm(temporary, { recursive: true, force: true });
}
