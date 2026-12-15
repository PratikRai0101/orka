import assert from "node:assert/strict";
import { spawnSync } from "node:child_process";
import { randomBytes, createHash, createHmac } from "node:crypto";
import { existsSync } from "node:fs";
import {
  mkdtemp,
  mkdir,
  readFile,
  stat,
  writeFile,
  rm,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { checkManagedRollout } from "./managed-rollout.js";
import { checkMcpImage } from "./mcp-image-check.js";
import { reserveImagePorts } from "./image-ports.js";

const [
  edition = "oss",
  image = `orka-test:${edition}`,
  composeFile = "deploy/ec2/compose.yml",
] = process.argv.slice(2);
assert.ok(["oss", "managed"].includes(edition));
const managed = edition === "managed";
const root = await mkdtemp(join(tmpdir(), "orka-image-"));
const name = `orka-image-${randomBytes(5).toString("hex")}`;
const ports = await reserveImagePorts();
const { port, mailPort } = ports;
const base = `http://127.0.0.1:${port}`,
  mailBase = `http://127.0.0.1:${mailPort}`;
const compose = resolve(composeFile),
  override = join(root, "test.json"),
  envFile = join(root, ".env");
const secret = "v1,whsec_" + randomBytes(32).toString("base64");
const dashboardSecret = randomBytes(32).toString("hex");
const accounts = join(root, "accounts");
await mkdir(accounts, { mode: 0o700 });
await writeFile(
  envFile,
  Object.entries({
    DOMAIN: "localhost",
    POSTGRES_PASSWORD: randomBytes(24).toString("hex"),
    AUTH_DB_PASSWORD: randomBytes(24).toString("hex"),
    API_DB_PASSWORD: randomBytes(24).toString("hex"),
    JWT_SECRET: randomBytes(48).toString("hex"),
    ORKA_OPERATOR_ENV_FILE: envFile,
    ...(managed
      ? {
          ORKA_IMAGE: image,
          DASHBOARD_PROXY_SECRET: dashboardSecret,
          GITHUB_CLIENT_ID: "Iv1fixture",
          GITHUB_CLIENT_SECRET: "fixture-secret",
          RESEND_API_KEY: "re_fixture",
          RESEND_FROM: "login@example.test",
          SEND_EMAIL_HOOK_SECRET: secret,
        }
      : {}),
  })
    .map(([k, v]) => `${k}=${v}`)
    .join("\n"),
  { mode: 0o600 },
);
const capture = join(root, "capture.mjs");
await writeFile(
  capture,
  `import {createServer} from 'node:http';
const messages=[];
createServer(async(req,res)=>{res.setHeader('Content-Type','application/json');
if(req.url==='/emails'&&req.method==='POST'){
  if(req.headers.authorization!=='Bearer re_fixture'){res.writeHead(401).end('{}');return;}
  const chunks=[];for await(const chunk of req)chunks.push(chunk);
  const mail=JSON.parse(Buffer.concat(chunks));
  const ID=String(messages.length+1);
  const To=[].concat(mail.to).map(Address=>({Address}));
  messages.unshift({ID,To,Subject:mail.subject,HTML:mail.html,Text:mail.text,ResendFrom:mail.from,ResendReplyTo:mail.reply_to,IdempotencyKey:req.headers['idempotency-key']});
  res.end(JSON.stringify({id:ID}));
}
else if(req.url==='/api/v1/messages')res.end(JSON.stringify({messages}));
else if(req.url.startsWith('/api/v1/message/'))res.end(JSON.stringify(messages.find(m=>m.ID===req.url.split('/').at(-1))));
else res.writeHead(404).end('{}');}).listen(8025,'0.0.0.0');`,
);
await writeFile(
  override,
  JSON.stringify({
    volumes: { "db-data": {}, "blob-data": {} },
    services: {
      ...(!managed
        ? {
            admin: {
              image,
              entrypoint: ["orka-server", "create-user"],
              environment: {
                AUTH_URL: "http://auth:9999",
                ORKA_OPERATOR_ENV: "/fixtures/operator.env",
              },
              user: `${process.getuid?.() ?? 1000}:${process.getgid?.() ?? 1000}`,
              volumes: [
                `${accounts}:/output`,
                `${envFile}:/fixtures/operator.env:ro`,
              ],
            },
          }
        : {}),
      db: { volumes: ["db-data:/var/lib/postgresql/data"] },
      ...(managed
        ? {
            "health-monitor": {
              environment: { PUBLIC_URL: "http://api:8080" },
              volumes: [`${root}:/run/orka-data-disk:ro`],
            },
            "hook-proxy": {
              image: "node:24-bookworm-slim",
              network_mode: "service:auth",
              volumes: [
                `${resolve("deploy/testing/email-hook-proxy.mjs")}:/proxy.mjs:ro`,
              ],
              command: ["node", "/proxy.mjs"],
            },
          }
        : {}),
      api: {
        image,
        pull_policy: "never",
        volumes: ["blob-data:/data/blobs"],
        environment: {
          PUBLIC_URL: base,
          // Managed publishes the API's own port, so it trusts no forwarded
          // address. OSS keeps the stack's setting behind its Caddy.
          ...(managed ? { TRUST_PROXY: "false" } : {}),
          GITHUB_ENABLED: "true",
          GITHUB_CLIENT_ID: "Iv1fixture",
          GITHUB_CLIENT_SECRET: "fixture-secret",
          GITHUB_REPOS_ENABLED: "true",
          GITHUB_REPOS_APP_SLUG: "orka-fixture",
          GITHUB_REPOS_TOKEN_KEY: randomBytes(32).toString("hex"),
          GITHUB_REPOS_WEBHOOK_SECRET: "fixture-github-webhook-".repeat(3),
          MAGIC_LINK_ENABLED: "true",
          SMTP_HOST: "mail",
          SMTP_PORT: "1025",
          SMTP_FROM: "login@example.test",
          SMTP_USER: "",
          SMTP_PASSWORD: "",
          MCP_ENABLED: "true",
          ...(managed
            ? {
                RESEND_API_KEY: "re_fixture",
                RESEND_FROM: "Orka <login@example.test>",
                SEND_EMAIL_HOOK_SECRET: secret,
                RESEND_API_URL: "http://mail:8025",
              }
            : {}),
        },
        ...(managed ? { ports: [`127.0.0.1:${port}:8080`] } : {}),
      },
      auth: {
        environment: {
          API_EXTERNAL_URL: base + "/auth",
          GOTRUE_SITE_URL: base,
          GOTRUE_EXTERNAL_GITHUB_ENABLED: String(managed),
          GOTRUE_EXTERNAL_GITHUB_CLIENT_ID: "Iv1fixture",
          GOTRUE_EXTERNAL_GITHUB_SECRET: "fixture-secret",
          GOTRUE_DISABLE_SIGNUP: String(!managed),
          GOTRUE_SMTP_HOST: "mail",
          GOTRUE_SMTP_PORT: "1025",
          GOTRUE_SMTP_USER: "",
          GOTRUE_SMTP_PASS: "",
          GOTRUE_SMTP_ADMIN_EMAIL: "login@example.test",
          GOTRUE_SMTP_MAX_FREQUENCY: "1s",
          ...(managed
            ? {
                GOTRUE_HOOK_SEND_EMAIL_ENABLED: "true",
                GOTRUE_HOOK_SEND_EMAIL_URI: "http://127.0.0.1:8081",
                GOTRUE_HOOK_SEND_EMAIL_SECRETS: secret,
              }
            : {}),
        },
      },
      mail: managed
        ? {
            image: "node:24-bookworm-slim",
            command: ["node", "/capture.mjs"],
            volumes: [`${capture}:/capture.mjs:ro`],
            ports: [`127.0.0.1:${mailPort}:8025`],
          }
        : {
            image: "axllent/mailpit:v1.27.8",
            ports: [`127.0.0.1:${mailPort}:8025`],
          },
    },
  }),
);
// OSS serves through the stack's own Caddy and Caddyfile, as a self-hosted
// server does. Plain HTTP on the reserved port stands in for the domain.
const proxy = join(root, "caddy.yml");
await writeFile(
  proxy,
  `services:
  caddy:
    environment:
      DOMAIN: http://127.0.0.1
    ports: !override ["127.0.0.1:${port}:80"]
    volumes: !override
      - type: bind
        source: ${JSON.stringify(resolve("deploy/ec2/Caddyfile"))}
        target: /etc/caddy/Caddyfile
        read_only: true
      - caddy-data:/data
    healthcheck:
      interval: 1s
volumes:
  caddy-data: {}
`,
);
const composeFiles = [
  compose,
  ...(managed ? [resolve("deploy/cloud/compose.yml")] : []),
  override,
  ...(managed ? [] : [proxy]),
];
const dc = (...args: string[]) => {
  const result = spawnSync(
    "docker",
    [
      "compose",
      "--env-file",
      envFile,
      "-p",
      name,
      ...composeFiles.flatMap((file) => ["-f", file]),
      ...args,
    ],
    { encoding: "utf8", maxBuffer: 5_000_000 },
  );
  if (result.status !== 0) {
    const logs =
      args[0] === "up" ? dc("logs", "--tail", "10", "auth", "api") : "";
    throw new Error(
      `Compose ${args[0]} failed: ${result.stderr.slice(-1200)}\n${logs}`,
    );
  }
  return result.stdout;
};
const wait = async (check: () => Promise<boolean>) => {
  for (let attempt = 0; attempt < 120; attempt++) {
    try {
      if (await check()) return;
    } catch {
      /* Container startup can take a few seconds. */
    }
    await new Promise((r) => setTimeout(r, 500));
  }
  throw new Error("Container readiness timed out");
};
const consumedMail = new Set<string>();
async function email(recipient: string, subject: RegExp) {
  let id = "";
  await wait(async () => {
    const inbox = (await (
      await fetch(mailBase + "/api/v1/messages")
    ).json()) as {
      messages: { ID: string; Subject: string; To: { Address: string }[] }[];
    };
    id =
      inbox.messages.find(
        (m) =>
          !consumedMail.has(m.ID) &&
          subject.test(m.Subject) &&
          m.To.some((to) => to.Address === recipient),
      )?.ID ?? "";
    return Boolean(id);
  });
  consumedMail.add(id);
  return (await (await fetch(mailBase + "/api/v1/message/" + id)).json()) as {
    HTML: string;
    Text: string;
    ResendFrom?: string;
    ResendReplyTo?: string;
    IdempotencyKey?: string;
  };
}
const post = (path: string, body: unknown, token?: string) =>
  fetch(base + path, {
    method: "POST",
    headers: {
      "Content-Type": "application/json",
      ...(token
        ? { Authorization: `Bearer ${token}`, "X-Orka-Governance": "1" }
        : {}),
    },
    body: JSON.stringify(body),
  });
type Session = {
  access_token: string;
  refresh_token: string;
  user: { id: string };
};
// A browser on an invite page: it keeps the page's sign-in cookie, follows no
// redirects and sends the page's origin with each form it posts.
function invitePage(path: string) {
  let cookie = "";
  return async (
    form?: Record<string, string>,
    headers: Record<string, string> = {},
  ) => {
    const response = await fetch(base + path, {
      method: form ? "POST" : "GET",
      redirect: "manual",
      headers: {
        ...(form
          ? {
              Origin: base,
              "Content-Type": "application/x-www-form-urlencoded",
            }
          : {}),
        ...(cookie ? { Cookie: cookie } : {}),
        ...headers,
      },
      body: form && new URLSearchParams(form),
    });
    for (const set of response.headers.getSetCookie()) {
      const [pair] = set.split(";");
      if (pair.startsWith("orka_join="))
        cookie = pair === "orka_join=" ? "" : pair;
    }
    return { status: response.status, html: await response.text() };
  };
}

async function passwordAccount(email: string) {
  const filename = email.split("@")[0] + ".json";
  dc("run", "--rm", "--no-deps", "admin", email, "--output", filename);
  const credentialPath = join(accounts, filename);
  assert.equal((await stat(credentialPath)).mode & 0o777, 0o600);
  const account = JSON.parse(await readFile(credentialPath, "utf8")) as {
    email: string;
    password: string;
  };
  const login = await post("/auth/token?grant_type=password", account);
  assert.equal(login.status, 200, "Admin-provisioned account sign-in failed");
  return {
    session: (await login.json()) as Session,
    password: account.password,
  };
}

async function emailAccount(
  address: string,
  {
    profile,
    useCode,
    fullName,
  }: { profile?: string; useCode?: boolean; fullName?: string } = {},
): Promise<Session> {
  const verifier = randomBytes(32).toString("base64url");
  const challenge = createHash("sha256").update(verifier).digest("base64url");
  const redirect =
    "orka://auth/callback" + (profile ? "?profile=" + profile : "");
  const requested = await post(
    "/auth/otp?" + new URLSearchParams({ redirect_to: redirect }),
    {
      email: address,
      ...(fullName ? { data: { full_name: fullName } } : {}),
      create_user: true,
      code_challenge: challenge,
      code_challenge_method: "s256",
    },
  );
  assert.equal(requested.status, 200);
  const { HTML: html } = await email(address, /^Sign in to Orka$/);
  const emailCode = html.match(/<h1>(\d{6,10})<\/h1>/)?.[1];
  assert.ok(emailCode);
  const link = html.match(/href="([^"]+)"/)?.[1]?.replaceAll("&amp;", "&");
  assert.ok(link);
  const url = new URL(link);
  assert.equal(url.pathname, "/auth/confirm");
  for (let scan = 0; scan < 2; scan++) {
    const preview = await fetch(url);
    assert.equal(preview.status, 200);
    assert.equal(preview.headers.get("referrer-policy"), "strict-origin");
  }
  assert.equal(
    (
      await post("/auth/verify", {
        email: address,
        token: emailCode === "000000" ? "999999" : "000000",
        type: "email",
      })
    ).status,
    403,
  );
  const confirm = () =>
    fetch(base + "/auth/confirm", {
      method: "POST",
      headers: { Origin: base },
      body: url.searchParams,
      redirect: "manual",
    });
  const verifyCode = () =>
    post("/auth/verify", { email: address, token: emailCode, type: "email" });
  if (useCode) {
    const login = await verifyCode();
    assert.equal(login.status, 200, await login.clone().text());
    assert.equal((await confirm()).status, 410);
    assert.equal((await verifyCode()).status, 403);
    return (await login.json()) as Session;
  }
  const verification = await confirm();
  assert.equal(verification.status, 200, await verification.clone().text());
  const handoff = (await verification.text()).match(/href="(orka:[^"]+)"/)?.[1];
  assert.ok(handoff);
  const callback = new URL(handoff.replaceAll("&amp;", "&"));
  assert.equal(callback.searchParams.get("profile"), profile ?? null);
  const code = callback.searchParams.get("code");
  assert.ok(code);
  const exchange = (code_verifier: string) =>
    post("/auth/token?grant_type=pkce", { auth_code: code, code_verifier });
  assert.equal(
    (await exchange(randomBytes(32).toString("base64url"))).status,
    400,
  );
  const login = await exchange(verifier);
  assert.equal(login.status, 200, await login.clone().text());
  assert.equal((await confirm()).status, 410);
  assert.equal((await verifyCode()).status, 403);
  assert.equal((await exchange(verifier)).status, 404);
  return (await login.json()) as Session;
}

try {
  dc(
    "up",
    "-d",
    "--wait",
    "api",
    "mail",
    ...(managed ? ["hook-proxy", "health-monitor"] : ["caddy"]),
  );
  await wait(async () => (await fetch(base + "/health")).ok);
  const instance = await (await fetch(base + "/v2/instance")).json();
  assert.equal(instance.mode, managed ? "cloud" : "self-hosted");
  assert.equal(instance.auth.password, true);
  assert.equal(instance.auth.github, managed);
  assert.equal(instance.auth.magicLink, managed);
  assert.equal(instance.auth.emailCode, managed);
  assert.equal(instance.auth.browserOrigin, undefined);
  // Without a Dashboard, the API's invite page joins in the browser.
  assert.equal(instance.browserJoin, 1);
  assert.equal(instance.itemCapture, 1);
  assert.equal(instance.repositories.github, 1);
  assert.equal((await fetch(base + "/v2/projects")).status, 401);
  for (const route of ["/auth/admin/users", "/auth/signup", "/auth/user"])
    assert.equal((await post(route, {})).status, 404);

  assert.equal((await fetch(base + "/v2/health/admin")).status, 404);
  if (managed) {
    const key = createHmac("sha256", dashboardSecret)
      .update("orka-managed-health-v1")
      .digest("hex");
    const monitor = (source: string) =>
      dc(
        "exec",
        "-T",
        "-e",
        "MONITOR_KEY=" + key,
        "mail",
        "node",
        "--input-type=module",
        "-e",
        `
        import assert from "node:assert/strict";
        const snapshot = "http://health-monitor:8081/snapshot";
        const options = { headers: { Authorization: "Bearer " + process.env.MONITOR_KEY } };
        ${source}
      `,
      );
    monitor(`
      assert.equal((await fetch(snapshot)).status, 404);
      assert.equal((await fetch("http://api:8082/traffic")).status, 404);
      assert.equal((await fetch("http://api:8082/traffic", options)).status, 200);
      const response = await fetch(snapshot, options);
      assert.equal(response.status, 200);
      const health = await response.json();
      assert.equal(health.slack, "not_configured");
      const updated = await fetch(snapshot, { ...options, method: "POST", body: JSON.stringify({
        ...health.policy, diskFreePercent: 21,
      }) });
      assert.equal(updated.status, 200);
    `);
    dc("restart", "health-monitor");
    await wait(async () => {
      monitor(`
        const health = await (await fetch(snapshot, options)).json();
        assert.equal(health.policy.diskFreePercent, 21);
        assert.equal(health.policy.revision, 1);
      `);
      return true;
    });
  } else {
    assert.ok(
      !dc("config", "--services").split(/\s+/).includes("health-monitor"),
    );
  }

  let session: Session, other: Session;
  if (managed) {
    session = await emailAccount("owner@example.test", {
      profile: "qa-login",
      fullName: "Ada Lovelace",
    });
    other = await emailAccount("other@example.test", { useCode: true });
  } else {
    for (const route of [
      "/auth/callback",
      "/auth/confirm",
      "/auth/verify",
      "/internal/dashboard/v2/instance",
    ])
      assert.equal((await fetch(base + route)).status, 404);
    for (const route of [
      "/auth/otp",
      "/auth/verify",
      "/auth/token?grant_type=pkce",
      "/auth/token?grant_type=password&grant_type=pkce",
    ])
      assert.equal((await post(route, {})).status, 404);
    ({ session } = await passwordAccount("owner@example.test"));
    ({ session: other } = await passwordAccount("other@example.test"));
  }
  const githubStatus = await post(
    "/v2/github/action",
    { action: "status", input: {} },
    session.access_token,
  );
  assert.equal(githubStatus.status, 200);
  assert.equal((await githubStatus.json()).connected, false);
  const projectResponse = await post(
    "/v2/projects",
    { name: "Image parity" },
    session.access_token,
  );
  assert.equal(projectResponse.status, 200);
  const project = (await projectResponse.json()).id as string;
  const apiHeaders = {
    Authorization: `Bearer ${session.access_token}`,
    "X-Orka-Governance": "1",
  };
  assert.equal(
    (
      await fetch(base + `/v2/sync/pull?projectId=${project}`, {
        headers: { Authorization: `Bearer ${other.access_token}` },
      })
    ).status,
    403,
  );
  assert.equal(instance.invites.email, true);
  const emailed = await post(
    "/v2/invites",
    { projectId: project, email: "other@example.test" },
    session.access_token,
  );
  assert.equal(emailed.status, 200, await emailed.clone().text());
  const { HTML: invitationHtml } = await email(
    "other@example.test",
    / invited you to Image parity on Orka$/,
  );
  // Only Orka Cloud's own source has the staff details that send the welcome
  // email; check their shape here, not their values.
  if (managed && existsSync("internal/server/staff_managed.go")) {
    const welcome = await email("owner@example.test", /^Welcome to Orka$/);
    assert.equal(welcome.IdempotencyKey, `orka-welcome-${session.user.id}`);
    assert.match(welcome.ResendFrom ?? "", /^[^<>@]+ <[^\s<>@]+@[^\s<>@]+>$/);
    assert.match(welcome.ResendReplyTo ?? "", /^[^\s<>@]+@[^\s<>@]+$/);
    assert.match(welcome.Text, /^Hey Ada,\n\n/);
    assert.match(welcome.HTML, /<p>Hey Ada,<\/p>/);
  }
  const invitationUrl = invitationHtml.match(
    /href="([^"]+\/join\/[a-f0-9]{48})"/,
  )?.[1];
  assert.ok(invitationUrl);
  const invitationToken = new URL(invitationUrl).pathname.split("/").at(-1)!;
  assert.equal((await fetch(invitationUrl)).status, 200);
  assert.equal(
    (await post("/v2/join", { token: invitationToken }, session.access_token))
      .status,
    403,
  );
  assert.equal(
    (await post("/v2/join", { token: invitationToken }, other.access_token))
      .status,
    200,
  );
  assert.equal(
    (await post("/v2/join", { token: invitationToken }, other.access_token))
      .status,
    400,
  );
  const inviteResponse = await post(
    "/v2/invites",
    { projectId: project },
    session.access_token,
  );
  assert.equal(inviteResponse.status, 200, await inviteResponse.clone().text());
  const invite = (await inviteResponse.json()) as {
    token: string;
    url: string;
  };
  assert.equal(invite.url, `${base}/join/${invite.token}`);
  const invitePath = `/join/${invite.token}`;
  for (const method of ["GET", "HEAD", "GET"]) {
    const response = await fetch(base + invitePath, { method });
    assert.equal(response.status, 200);
    assert.equal(response.headers.get("cache-control"), "no-store");
    // Its forms post to the page, so it sends only its origin as a referrer.
    assert.equal(response.headers.get("referrer-policy"), "strict-origin");
    if (method === "GET") {
      const html = await response.text();
      assert.ok(html.includes("Join Image parity"));
      assert.ok(html.includes('value="signin"'));
      assert.ok(
        html.includes(
          `orka://join/${invite.token}?server=${encodeURIComponent(base)}`,
        ),
      );
    }
  }
  // The page reads only its own forms, posted from its own origin.
  assert.equal((await post(invitePath, {})).status, 400);
  assert.equal(
    (
      await invitePage(invitePath)(
        { action: "signin", email: "other@example.test", password: "wrong" },
        { Origin: "https://attacker.example" },
      )
    ).status,
    403,
  );
  // An existing member's redemption leaves the link valid for its recipient.
  assert.equal(
    (await post("/v2/join", { token: invite.token }, other.access_token))
      .status,
    200,
  );
  assert.equal((await fetch(base + invitePath)).status, 200);
  const newcomer = managed
    ? await emailAccount("newcomer@example.test", { useCode: true })
    : (await passwordAccount("newcomer@example.test")).session;
  assert.equal(
    (await post("/v2/join", { token: invite.token }, newcomer.access_token))
      .status,
    200,
  );
  assert.equal((await fetch(base + invitePath)).status, 410);
  if (!managed) {
    // A teammate joins from an invite sent to their email, in the browser.
    // The page signs them in with GoTrue's password grant through Caddy. Only
    // an email GoTrue returns as confirmed accepts an invite sent to it.
    const joiner = await passwordAccount("joiner@example.test");
    const sent = await post(
      "/v2/invites",
      { projectId: project, email: "joiner@example.test" },
      session.access_token,
    );
    assert.equal(sent.status, 200, await sent.clone().text());
    const { HTML: joinerInvitation } = await email(
      "joiner@example.test",
      / invited you to Image parity on Orka$/,
    );
    const joinerUrl = joinerInvitation.match(
      /href="([^"]+\/join\/[a-f0-9]{48})"/,
    )?.[1];
    assert.ok(joinerUrl);
    const page = invitePage(new URL(joinerUrl).pathname);
    const signedIn = await page({
      action: "signin",
      email: "joiner@example.test",
      password: joiner.password,
    });
    assert.equal(signedIn.status, 303, signedIn.html);
    const joining = await page();
    assert.equal(joining.status, 200);
    assert.ok(joining.html.includes("Signed in as joiner@example.test."));
    const proof = joining.html.match(/name="proof" value="([^"]+)"/)?.[1];
    assert.ok(proof, joining.html);
    const joined = await page({ action: "join", proof });
    assert.equal(joined.status, 303, joined.html);
    const member = await page();
    assert.equal(member.status, 200);
    assert.ok(member.html.includes("You’re a member of Image parity"));
  }
  // Simulate dormant accounts at upgrade, then run the exact operator backfill
  // against this disposable stack's real GoTrue schema and restricted API role.
  dc(
    "exec",
    "-T",
    "db",
    "psql",
    "-U",
    "postgres",
    "-d",
    "orka",
    "-v",
    "ON_ERROR_STOP=1",
    "-c",
    "update orka.env_profiles set email=null",
  );
  dc(
    "exec",
    "-T",
    "db",
    "psql",
    "-U",
    "postgres",
    "-d",
    "orka",
    "-v",
    "ON_ERROR_STOP=1",
    "-c",
    await readFile(resolve("deploy/ec2/backfill-member-emails.sql"), "utf8"),
  );
  const catalogResponse = await post(
    "/v2/governance/action",
    { action: "catalog", input: { projectId: project } },
    session.access_token,
  );
  assert.equal(
    catalogResponse.status,
    200,
    await catalogResponse.clone().text(),
  );
  const catalog = (await catalogResponse.json()) as {
    members: { email: string }[];
  };
  assert.deepEqual(catalog.members.map((member) => member.email).sort(), [
    ...(managed ? [] : ["joiner@example.test"]),
    "newcomer@example.test",
    "other@example.test",
    "owner@example.test",
  ]);
  assert.equal(
    (await post("/v2/invites", { projectId: project }, other.access_token))
      .status,
    403,
  );
  const data = "Shared image parity content\n",
    hash = createHash("sha256").update(data).digest("hex");
  assert.equal(
    (
      await fetch(base + `/v2/blobs/${project}/${hash}`, {
        method: "PUT",
        headers: apiHeaders,
        body: data,
      })
    ).status,
    200,
  );
  assert.equal(
    (
      await fetch(base + `/v2/blobs/${project}/${hash}`, {
        headers: {
          Authorization: `Bearer ${other.access_token}`,
          "X-Orka-Governance": "1",
        },
      })
    ).status,
    404, // A member cannot read another person's unpublished upload.
  );
  await checkMcpImage(base, project, session.access_token);
  const connectorChainScript = process.env.ORKA_CONNECTOR_CHAIN_SCRIPT;
  if (connectorChainScript) {
    const fixturePath = join(root, "connector-service-fixture.json");
    await writeFile(
      fixturePath,
      JSON.stringify({
        serviceOrigin: base,
        projectId: project,
        accounts: [
          {
            id: session.user.id,
            email: "owner@example.test",
            accessToken: session.access_token,
            refreshToken: session.refresh_token,
          },
          {
            id: other.user.id,
            email: "other@example.test",
            accessToken: other.access_token,
            refreshToken: other.refresh_token,
          },
        ],
      }),
      { mode: 0o600 },
    );
    try {
      const chain = spawnSync(
        "python3",
        [connectorChainScript, "--service-fixture", fixturePath],
        { stdio: "inherit", env: process.env },
      );
      assert.equal(chain.status, 0, "Native connector chain acceptance failed");
    } finally {
      await rm(fixturePath, { force: true });
    }
  }

  const refresh = await post("/auth/token?grant_type=refresh_token", {
    refresh_token: session.refresh_token,
  });
  assert.equal(refresh.status, 200);
  const refreshed = (await refresh.json()) as Session;
  const authorize = await fetch(
    base +
      "/auth/authorize?" +
      new URLSearchParams({
        provider: "github",
        redirect_to: "orka://auth/callback",
        code_challenge_method: "s256",
        code_challenge: randomBytes(32).toString("base64url"),
      }),
    { redirect: "manual" },
  );
  if (managed) {
    assert.equal(authorize.status, 302);
    assert.equal(
      new URL(authorize.headers.get("location")!).hostname,
      "github.com",
    );
    assert.ok(
      new URL(authorize.headers.get("location")!).searchParams.get("state"),
    );
    // GoTrue's IP limiter must see a server-derived identity even when callers spoof headers.
    let throttled = false;
    for (let attempt = 0; attempt < 70; attempt++) {
      const response = await fetch(base + "/auth/verify", {
        method: "POST",
        headers: {
          "Content-Type": "application/json",
          "X-Orka-Client-IP": `fake-${attempt}`,
          "X-Forwarded-For": `192.0.2.${attempt + 1}`,
        },
        body: JSON.stringify({
          email: "other@example.test",
          token: "000000",
          type: "email",
        }),
      });
      if (response.status === 429) {
        throttled = true;
        break;
      }
    }
    assert.ok(
      throttled,
      "Verification attempts must be rate limited even with forged forwarding headers",
    );
  } else {
    assert.equal(authorize.status, 404);
  }
  // Backup and restore run against the final image and validate every stored blob.
  for (const script of ["backup.sh", "restore-check.sh"]) {
    const result = spawnSync(
      "bash",
      [resolve("deploy/ec2", script), join(root, "backup")],
      {
        cwd: resolve("deploy/ec2"),
        env: {
          ...process.env,
          COMPOSE_FILE: `${compose}:${override}`,
          COMPOSE_PROJECT_NAME: name,
          COMPOSE_ENV_FILES: envFile,
        },
        encoding: "utf8",
        maxBuffer: 2_000_000,
      },
    );
    assert.equal(result.status, 0, `${script}: ${result.stderr}`);
  }
  await wait(async () => (await fetch(base + "/health")).ok);
  assert.equal(
    await (
      await fetch(base + `/v2/blobs/${project}/${hash}`, {
        headers: apiHeaders,
      })
    ).text(),
    data,
  );
  // Signed blob links. A self-hosted API signs with a key of its own, and Orka
  // Cloud only with ORKA_BLOB_LINK_KEY, which this stack leaves out.
  const signLinks = (token: string, hashes: string[]) =>
    post("/v2/blobs/links", { projectId: project, hashes }, token);
  const signedPath = `/v2/blobs/signed/${project}/${hash}`;
  if (managed) {
    assert.equal(instance.blobLinks, undefined);
    assert.equal((await signLinks(session.access_token, [hash])).status, 404);
    assert.equal((await fetch(base + signedPath)).status, 404);
    assert.match(dc("logs", "api"), /blob_links_disabled/);
  } else {
    assert.equal(instance.blobLinks, 1);
    const link = async (token: string, linkHash: string) => {
      const response = await signLinks(token, [linkHash]);
      assert.equal(response.status, 200, await response.clone().text());
      const { links, missing } = (await response.json()) as {
        links: { url: string }[];
        missing: string[];
      };
      assert.deepEqual(missing, []);
      return links[0].url;
    };
    // The link works through Caddy without an Authorization header.
    const ownerLink = await link(session.access_token, hash);
    assert.ok(ownerLink.startsWith(base + signedPath + "?"));
    const download = await fetch(ownerLink);
    assert.equal(download.status, 200);
    assert.equal(download.headers.get("content-disposition"), "attachment");
    assert.equal(await download.text(), data);
    const ranged = await fetch(ownerLink, { headers: { Range: "bytes=7-11" } });
    assert.equal(ranged.status, 206);
    assert.equal(await ranged.text(), data.slice(7, 12));
    // Another member can't read the owner's unpublished upload.
    assert.deepEqual(
      await (await signLinks(other.access_token, [hash])).json(),
      { links: [], missing: [hash] },
    );
    // Removing a member ends the links they asked for.
    const upload = "Newcomer's upload\n",
      uploadHash = createHash("sha256").update(upload).digest("hex");
    assert.equal(
      (
        await fetch(base + `/v2/blobs/${project}/${uploadHash}`, {
          method: "PUT",
          headers: {
            Authorization: `Bearer ${newcomer.access_token}`,
            "X-Orka-Governance": "1",
          },
          body: upload,
        })
      ).status,
      200,
    );
    const newcomerLink = await link(newcomer.access_token, uploadHash);
    assert.equal(await (await fetch(newcomerLink)).text(), upload);
    const governance = (action: string, input: Record<string, unknown>) =>
      post(
        "/v2/governance/action",
        { action, input: { projectId: project, ...input } },
        session.access_token,
      );
    const { policyRevision } = (await (
      await governance("catalog", {})
    ).json()) as { policyRevision: number };
    const removal = await governance("remove-member", {
      userId: newcomer.user.id,
      expectedPolicyRevision: policyRevision,
    });
    assert.equal(removal.status, 200, await removal.clone().text());
    assert.equal((await fetch(newcomerLink)).status, 404);
    // Caddy logs a request it can't proxy, without the link's query, any
    // other credential in a query, an invite's token or the dashboard's and
    // hosted MCP's keys. The restarted API signs with a new key, so the old
    // link stops working.
    dc("stop", "api");
    assert.equal((await fetch(ownerLink)).status, 502);
    const secret = () => randomBytes(16).toString("hex");
    const credentials = [
      `/v2/artifacts/public?token=${secret()}&cursor=kept`,
      `/v2/handoffs/public/download?token=${secret()}`,
      `/auth/confirm?token=${secret()}&type=magiclink&redirect_to=orka%3A%2F%2Fauth%2Fcallback`,
      `/auth/callback?code=${secret()}&state=kept`,
      `/hosted-mcp/consent?transaction=${secret()}`,
      // The API decodes parameter names, so these are the same credentials.
      `${signedPath}?%75=${secret()}&%65xp=${secret()}&%73ig=${secret()}`,
      `/v2/artifacts/public?%74oken=${secret()}&cursor=kept`,
      `/auth/callback?%63ode=${secret()}&state=kept`,
      `/hosted-mcp/consent?%74ransaction=${secret()}`,
    ].map((path) => new URL(path, base));
    const invite = randomBytes(24).toString("hex");
    const keys = {
      "X-Orka-Dashboard-Key": secret(),
      "X-Orka-Hosted-Mcp-Key": secret(),
    };
    for (const url of [...credentials, new URL(`/join/${invite}`, base)])
      assert.equal((await fetch(url, { headers: keys })).status, 502);
    dc("start", "api");
    await wait(async () => (await fetch(base + "/health")).ok);
    const caddyLogs = dc("logs", "caddy");
    assert.ok(
      caddyLogs.includes(`${signedPath}?u=REDACTED&exp=REDACTED&sig=REDACTED`),
      "Caddy must log the link's 502 without its query",
    );
    for (const [name, value] of new URL(ownerLink).searchParams)
      assert.ok(
        !caddyLogs.includes(`${name}=${value}`),
        `Caddy logged the link's ${name}`,
      );
    const kept = ["cursor", "type", "redirect_to", "state"];
    for (const url of credentials) {
      assert.ok(caddyLogs.includes(url.pathname), `Caddy must log ${url}`);
      for (const [name, value] of url.searchParams)
        if (!kept.includes(name))
          assert.ok(!caddyLogs.includes(value), `Caddy logged ${name}`);
    }
    assert.ok(caddyLogs.includes("/join/REDACTED"), "Caddy must log the join");
    assert.ok(!caddyLogs.includes(invite), "Caddy logged the invite's token");
    for (const [name, value] of Object.entries(keys))
      assert.ok(!caddyLogs.includes(value), `Caddy logged ${name}`);
    // Other parameters stay.
    for (const parameter of [
      "cursor=kept",
      "type=magiclink",
      "redirect_to=orka%3A%2F%2Fauth%2Fcallback",
      "state=kept",
    ])
      assert.ok(caddyLogs.includes(parameter), `Caddy dropped ${parameter}`);
    assert.equal((await fetch(ownerLink)).status, 403);
  }
  if (managed) {
    await checkManagedRollout({
      root,
      projectName: name,
      envFile,
      composeFiles,
      session: refreshed,
      trafficKey: createHmac("sha256", dashboardSecret)
        .update("orka-managed-health-v1")
        .digest("hex"),
    });
  }
  if (!managed) {
    // GoTrue limits a client's password attempts by the address the API
    // sends it. Through Caddy, forged forwarding headers can't change that
    // address, so the page soon says to wait. This runs last because it
    // holds back this client's GoTrue sign-ins for a while.
    const limitedInvite = await post(
      "/v2/invites",
      { projectId: project },
      session.access_token,
    );
    assert.equal(limitedInvite.status, 200);
    const page = invitePage(
      `/join/${((await limitedInvite.json()) as { token: string }).token}`,
    );
    let limited = false;
    for (let attempt = 0; attempt < 70 && !limited; attempt++) {
      const { status, html } = await page(
        {
          action: "signin",
          email: "joiner@example.test",
          password: "not-the-password",
        },
        {
          "X-Forwarded-For": `192.0.2.${attempt + 1}`,
          "X-Orka-Client-IP": `198.51.100.${attempt + 1}`,
        },
      );
      assert.equal(status, 200);
      limited = html.includes(
        "Too many sign-in attempts. Wait a minute, then try again.",
      );
      assert.ok(limited || html.includes("Invalid email or password."), html);
    }
    assert.ok(
      limited,
      "Password attempts on the invite page must be limited per client, even with forged forwarding headers",
    );
  }
  console.log(
    `Passed ${edition} image: actual GoTrue, ${managed ? "signed Resend hook, scanner-safe desktop PKCE and email code, GitHub redirect" : "admin-provisioned password-only sign-in, browser join and its sign-in limit through Caddy"}, project invites, session refresh, membership/blob isolation, desktop-native connector inventory/read/write/handoff, retired remote paths and old token rejection, coordinated backup/restore.`,
  );
} finally {
  try {
    dc("down", "--volumes", "--remove-orphans");
  } finally {
    try {
      await rm(root, { recursive: true, force: true });
    } finally {
      ports.release();
    }
  }
}
