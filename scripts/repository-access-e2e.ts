import assert from "node:assert/strict";
import { execFileSync, spawn } from "node:child_process";
import { createHash, randomUUID } from "node:crypto";
import { DatabaseSync } from "node:sqlite";
import { createServer } from "node:http";
import {
  mkdtemp,
  mkdir,
  readFile,
  realpath,
  rm,
  stat,
  writeFile,
} from "node:fs/promises";
import { tmpdir } from "node:os";
import { join, resolve } from "node:path";
import { createInterface } from "node:readline";
import { once } from "node:events";

const home = await mkdtemp(join(tmpdir(), "orka-repository-access-"));
const binary =
  process.env.ORKA_TEST_NATIVE_BINARY ??
  resolve("apps/mac/src-tauri/target/debug/portable-workspace-mac");
let state = "ready",
  checks = 0,
  credentials = 0;
let catalogFailure = 0;
let removalCatalog:
  | {
      id: string;
      name: string;
      role: string;
      governed?: boolean;
      archivedAt?: string;
      sources: { id: string; name: string; removedAt?: string }[];
    }[]
  | null = null;
const catalogRequests: string[] = [];
const repository = {
  id: "4242",
  fullName: "fixtures/private-repo",
  cloneUrl: "https://github.com/fixtures/private-repo.git",
  defaultBranch: "main",
  private: true,
};
const addedRepository = {
  ...repository,
  id: "8484",
  fullName: "fixtures/new-repo",
  cloneUrl: "https://github.com/fixtures/new-repo.git",
};
const formerRepository = "fixtures/former-repo";
const formerUrl = `https://github.com/${formerRepository}.git`;
const formerPin = createHash("sha256")
  .update(`orka-remote-v1:github.com/${formerRepository}`)
  .digest("hex");
const movedRepository = { ...repository, previousCloneUrls: [formerUrl] };
const movedAgain = {
  ...repository,
  fullName: "fixtures/moved-again",
  cloneUrl: "https://github.com/fixtures/moved-again.git",
  previousCloneUrls: [formerUrl, repository.cloneUrl],
};
const inaccessibleRemote = "fixtures/inaccessible";
const matchRequests: string[] = [];
let unavailableRemoteReason = "github-access";
let recovery:
  | {
      linked: boolean;
      unavailable: boolean;
      capabilitiesUnavailable?: boolean;
      unavailableSource?: string;
      role?: "owner" | "member";
      registered?: { id: string; name: string; remoteKey?: string }[];
    }
  | undefined;
const server = createServer((req, res) => {
  void (async () => {
    const chunks: Buffer[] = [];
    for await (const chunk of req) chunks.push(Buffer.from(chunk));
    const input = JSON.parse(Buffer.concat(chunks).toString() || "{}") as {
      action: string;
      input?: {
        sourceId?: string;
        remote?: string;
        previousRemote?: string;
        expectedRemoteKey?: string;
        expectedRevision?: number;
        expectedRepositoryId?: string;
      };
      sourceId?: string;
      remoteKey?: string;
      sources?: { id: string; name: string; remoteKey?: string }[];
    };
    res.setHeader("Content-Type", "application/json");
    if (recovery) {
      if (req.url === "/v2/projects/capabilities") {
        if (recovery.capabilitiesUnavailable) {
          res.statusCode = 503;
          res.end(
            JSON.stringify({ error: "Capabilities temporarily unavailable" }),
          );
          return;
        }
        res.end(
          JSON.stringify({ sourceRemoteKey: 1, sourceRepositoryRecovery: 1 }),
        );
        return;
      }
      if (req.url?.startsWith("/v2/projects?")) {
        res.end(
          JSON.stringify([
            {
              id: projectId,
              name: "Repository test",
              role: recovery.role ?? "owner",
              sources: [
                {
                  id: sourceId,
                  name: "private-repo",
                  remoteKey: formerPin,
                  ...(recovery.linked
                    ? {
                        repository: { ...movedRepository, revision: 1 },
                        repositoryRevision: 1,
                      }
                    : {}),
                },
                ...(recovery.registered ?? []),
              ],
            },
          ]),
        );
        return;
      }
      if (input.action === "verify-source") {
        const reply =
          recovery.unavailable ||
          (recovery.unavailableSource &&
            input.input?.sourceId === recovery.unavailableSource)
            ? { state: "unavailable", reason: "github-access" }
            : input.input?.remote === inaccessibleRemote
              ? { state: "unavailable", reason: "github-access" }
              : recovery.linked && input.input?.remote === movedAgain.fullName
                ? {
                    state: "verified",
                    repository: movedAgain,
                    remoteKey: formerPin,
                    bindingRevision: 1,
                  }
                : input.input?.remote !== repository.fullName
                  ? { state: "different" }
                  : recovery.linked
                    ? {
                        state: "verified",
                        repository: movedRepository,
                        remoteKey: formerPin,
                        bindingRevision: 1,
                      }
                    : input.input?.previousRemote === formerRepository
                      ? {
                          state: "repairable",
                          repository,
                          remoteKey: formerPin,
                          bindingRevision: 0,
                        }
                      : { state: "needs-owner" };
        res.end(JSON.stringify(reply));
        return;
      }
      if (input.action === "match-source") {
        matchRequests.push(input.input?.remote ?? "");
        res.end(
          JSON.stringify(
            recovery.unavailable
              ? { state: "unavailable", reason: "retry" }
              : input.input?.remote === inaccessibleRemote
                ? { state: "unavailable", reason: unavailableRemoteReason }
                : recovery.linked && input.input?.remote === movedAgain.fullName
                  ? { state: "matched", sourceId }
                  : { state: "no-match" },
          ),
        );
        return;
      }
      if (req.url === "/v2/projects/sources" && req.method === "POST") {
        (recovery.registered ??= []).push(...(input.sources ?? []));
        res.end(JSON.stringify({ ok: true }));
        return;
      }
      if (input.action === "set-source-remote") {
        const source = recovery.registered?.find(
          (source) => source.id === input.sourceId,
        );
        if (source && input.remoteKey) {
          source.remoteKey ??= input.remoteKey;
          res.end(
            JSON.stringify({
              sourceId: source.id,
              remoteKey: source.remoteKey,
            }),
          );
          return;
        }
      }
      if (input.action === "repair-source") {
        assert.equal(input.input?.previousRemote, formerRepository);
        assert.equal(input.input?.expectedRemoteKey, formerPin);
        assert.equal(input.input?.expectedRevision, 0);
        assert.equal(input.input?.expectedRepositoryId, repository.id);
        recovery.linked = true;
        res.end(
          JSON.stringify({
            state: "verified",
            repository: movedRepository,
            remoteKey: formerPin,
            bindingRevision: 1,
          }),
        );
        return;
      }
    }
    if (catalogFailure && req.url?.startsWith("/v2/projects?")) {
      res.statusCode = catalogFailure;
      res.end(JSON.stringify({ error: "Project catalog is unavailable" }));
      return;
    }
    if (removalCatalog && req.url === "/v2/projects/capabilities") {
      res.end(JSON.stringify({ sourcesRemoval: 1 }));
      return;
    }
    if (removalCatalog && req.url === "/v2/projects/sources/remove") {
      const source = removalCatalog[0].sources[0];
      source.removedAt = "2026-11-13T00:00:00Z";
      res.end(
        JSON.stringify({ sourceId: source.id, removedAt: source.removedAt }),
      );
      return;
    }
    if (removalCatalog && req.url?.startsWith("/v2/projects")) {
      catalogRequests.push(req.url);
      res.end(
        JSON.stringify(
          req.url.includes("includeArchived=true")
            ? removalCatalog
            : removalCatalog.filter((project) => !project.archivedAt),
        ),
      );
      return;
    }
    if (input.action === "access") {
      checks++;
      if (state === "offline") {
        res.statusCode = 503;
        res.end(JSON.stringify({ error: "Service unavailable" }));
        return;
      }
      const added = input.input?.sourceId === addedSourceId;
      res.end(
        JSON.stringify({
          state,
          repository: added ? addedRepository : repository,
          bindingRevision: added ? 1 : revision,
        }),
      );
    } else if (input.action === "bind") {
      res.end(JSON.stringify({ repository, revision: revision + 1 }));
    } else if (input.action === "add-source") {
      res.end(
        JSON.stringify({
          sourceId: addedSourceId,
          repository: addedRepository,
          revision: 1,
        }),
      );
    } else if (input.action === "clone-credentials") {
      credentials++;
      res.statusCode = 403;
      res.end(JSON.stringify({ error: "GitHub access revoked" }));
    } else res.end(JSON.stringify({ ok: true }));
  })().catch(() => {
    res.statusCode = 500;
    res.end(JSON.stringify({ error: "Invalid fixture request" }));
  });
});
await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
const address = server.address();
assert.ok(address && typeof address !== "string");
const service = `http://127.0.0.1:${address.port}`;
const user = randomUUID(),
  projectId = randomUUID(),
  sourceId = randomUUID(),
  addedSourceId = randomUUID();
let revision = 1;
function native() {
  const child = spawn(binary, ["--orka-native-test"], {
    env: {
      ...process.env,
      ORKA_TEST_HOME: home,
      CODEX_HOME: join(home, ".codex"),
      CLAUDE_CONFIG_DIR: join(home, ".claude"),
    },
    stdio: ["pipe", "pipe", "pipe"],
  });
  const pending: {
    resolve: (value: unknown) => void;
    reject: (error: Error) => void;
  }[] = [];
  createInterface({ input: child.stdout }).on("line", (line) => {
    const next = pending.shift();
    if (!next) return;
    const value = JSON.parse(line) as { value: unknown; error?: string };
    if (value.error) next.reject(new Error(value.error));
    else next.resolve(value.value);
  });
  let stderr = "";
  child.stderr.on("data", (chunk) => {
    stderr += String(chunk);
  });
  const exited = new Promise<void>((done) => {
    child.once("exit", () => {
      for (const item of pending.splice(0))
        item.reject(new Error(stderr || "Native process exited"));
      done();
    });
    child.once("error", (error) => {
      for (const item of pending.splice(0)) item.reject(error);
      done();
    });
  });
  return {
    request: <T>(input: unknown) =>
      new Promise<T>((resolve, reject) => {
        pending.push({ resolve: (value) => resolve(value as T), reject });
        child.stdin.write(JSON.stringify(input) + "\n");
      }),
    close: async () => {
      child.stdin.end();
      await exited;
    },
  };
}
let mac = native();
async function setup(account = user, origin = service) {
  await mac.request({
    action: "setup",
    user: account,
    url: origin,
    projectId,
    path: home,
    sources: [
      {
        id: sourceId,
        name: "private-repo",
        path: null,
        repository: { ...repository, revision },
      },
    ],
  });
}
const command = <T>(
  operation: string,
  input: unknown = {},
  account = user,
  origin = service,
) =>
  mac.request<T>({
    action: "repository",
    operation,
    input,
    context: { user: account, service: origin },
  });
const input = { projectId, sourceId };
const check = (force = false, account = user, origin = service) =>
  command<{ state: string; bindingRevision: number }>(
    "access-status",
    { ...input, force },
    account,
    origin,
  );
const database = () =>
  new DatabaseSync(
    join(
      home,
      "orka",
      "services",
      createHash("sha256").update(service).digest("hex"),
      user,
      "sync.sqlite",
    ),
  );
try {
  await setup();
  assert.equal((await check()).state, "ready");
  assert.equal((await check()).state, "ready");
  assert.equal(
    checks,
    1,
    "Opening the same repo again must reuse today's check",
  );
  await assert.rejects(
    command("access-status", { ...input, repositoryId: "stale-repository" }),
    /Repository link changed/,
  );
  state = "access_unavailable";
  await mkdir(join(home, "checkouts"));
  await command("clone", {
    ...input,
    directory: join(home, "checkouts"),
    folderName: "private-repo",
  });
  for (let i = 0; i < 50; i++) {
    const jobs = await command<{ state: string }[]>("jobs");
    if (jobs[0]?.state === "failed") break;
    await new Promise((done) => setTimeout(done, 50));
  }
  assert.equal(
    credentials,
    1,
    "A cached green tick must never bypass the live clone authorization",
  );
  assert.equal((await command<{ state: string }[]>("jobs"))[0].state, "failed");
  const sync = spawn(
    "/usr/bin/python3",
    [
      "-c",
      "import fcntl,sys,time;f=open(sys.argv[1],'a+');fcntl.flock(f,fcntl.LOCK_EX);print('held',flush=True);time.sleep(1)",
      join(home, "orka", "workspace.lock"),
    ],
    { stdio: ["ignore", "pipe", "inherit"] },
  );
  await once(sync.stdout, "data");
  const waited = Date.now();
  await command("bind", {
    ...input,
    repositoryId: "4242",
    expectedRevision: revision,
  });
  assert.ok(
    Date.now() - waited >= 500,
    "Linking a repository waits for a running sync instead of failing",
  );
  const afterBind = await check(true);
  assert.equal(afterBind.state, "access_unavailable");
  assert.equal(afterBind.bindingRevision, revision + 1);
  assert.equal(checks, 2);
  state = "ready";
  const db = database();
  const key = `repository-access:${projectId}:${sourceId}`;
  const saved = JSON.parse(
    (
      db.prepare("select value from meta where key=?").get(key) as {
        value: string;
      }
    ).value,
  ) as { checkedAt: string };
  saved.checkedAt = new Date(Date.now() - 2 * 86400000).toISOString();
  db.prepare("update meta set value=? where key=?").run(
    JSON.stringify(saved),
    key,
  );
  db.close();
  assert.equal((await check()).state, "ready");
  assert.equal(checks, 3, "A previous day's status must be refreshed");
  await command("disconnect");
  assert.equal((await check()).state, "ready");
  assert.equal(
    checks,
    4,
    "Changing GitHub authorization must invalidate the saved status",
  );
  revision = 3;
  await setup();
  await check();
  assert.equal(
    checks,
    5,
    "Changing the repository binding must invalidate its status",
  );
  await mac.close();
  mac = native();
  await setup();
  await check();
  assert.equal(
    checks,
    6,
    "A new app launch must verify even a status saved today",
  );
  const other = randomUUID();
  await setup(other);
  state = "access_unavailable";
  assert.equal((await check(false, other)).state, "access_unavailable");
  assert.equal(
    checks,
    7,
    "Another account cannot inherit the first account's green tick",
  );
  await assert.rejects(check(false, user), /Account or service changed/);
  const otherOrigin = service.replace("127.0.0.1", "localhost");
  await setup(other, otherOrigin);
  state = "ready";
  assert.equal((await check(false, other, otherOrigin)).state, "ready");
  assert.equal(checks, 8, "Another service cannot inherit a cached status");
  await assert.rejects(
    check(false, other, service),
    /Account or service changed/,
  );
  state = "offline";
  await assert.rejects(check(true, other, otherOrigin), /503/);
  await assert.rejects(check(false, other, otherOrigin), /503/);
  state = "ready";
  assert.equal(
    (await check(false, other, otherOrigin)).state,
    "ready",
    "A failed refresh must never revive an older green status",
  );
  await setup();
  catalogFailure = 503;
  const added = await command<{ sourceId: string }>("add-source", {
    projectId,
    repositoryId: "8484",
  });
  assert.equal(added.sourceId, addedSourceId);
  const clone = await command<{ sourceId: string; repositoryId: string }>(
    "clone",
    {
      projectId,
      sourceId: added.sourceId,
      directory: join(home, "checkouts"),
      folderName: "new-repo",
    },
  );
  assert.equal(clone.sourceId, addedSourceId);
  assert.equal(clone.repositoryId, "8484");
  for (let i = 0; i < 50 && credentials < 2; i++) {
    await new Promise((done) => setTimeout(done, 50));
  }
  assert.equal(
    credentials,
    2,
    "A new source can start cloning when the catalog GET is unavailable",
  );
  const checkout = join(home, "checkouts", "completed-new-repo");
  execFileSync("/usr/bin/git", ["init", "--quiet", checkout]);
  execFileSync("/usr/bin/git", [
    "-C",
    checkout,
    "remote",
    "add",
    "origin",
    addedRepository.cloneUrl,
  ]);
  const destination = await realpath(checkout);
  const identity = await stat(destination, { bigint: true });
  const jobId = randomUUID();
  const checkoutDb = database();
  checkoutDb.prepare("INSERT INTO meta (key,value) VALUES (?,?)").run(
    `repository-job:${jobId}`,
    JSON.stringify({
      id: jobId,
      projectId,
      sourceId: addedSourceId,
      repositoryId: addedRepository.id,
      bindingRevision: 1,
      destination,
      folderIdentity: `${identity.dev}:${identity.ino}`,
      state: "interrupted",
    }),
  );
  const readProject = () =>
    String(
      checkoutDb.prepare("SELECT value FROM projects WHERE id=?").get(projectId)
        ?.value,
    );
  const readSource = () =>
    (
      JSON.parse(readProject()) as { sources: { id: string; path?: string }[] }
    ).sources.find((source) => source.id === addedSourceId);
  const finish = () =>
    command<{ state: string }>("retry-connect", { id: jobId });
  try {
    catalogFailure = 403;
    await assert.rejects(finish(), /403: Project catalog is unavailable/);
    catalogFailure = 503;
    state = "access_unavailable";
    await assert.rejects(finish(), /GitHub access changed/);
    state = "ready";

    const unchanged = readProject();
    const changed = JSON.parse(unchanged) as {
      sources: { id: string; repositoryRevision?: number }[];
    };
    changed.sources.find(
      (source) => source.id === addedSourceId,
    )!.repositoryRevision = 2;
    const saveProject = checkoutDb.prepare(
      "UPDATE projects SET value=? WHERE id=?",
    );
    saveProject.run(JSON.stringify(changed), projectId);
    await assert.rejects(finish(), /Repository link or GitHub access changed/);
    saveProject.run(unchanged, projectId);
    assert.equal(readSource()?.path, undefined);

    assert.equal((await finish()).state, "connected");
    assert.equal(readSource()?.path, destination);
  } finally {
    checkoutDb.close();
  }
  catalogFailure = 0;

  recovery = { linked: false, unavailable: false };
  await mac.request({
    action: "setup",
    user,
    url: service,
    projectId,
    path: home,
    sources: [{ id: sourceId, name: "private-repo", remoteKey: formerPin }],
  });
  const addRemote = (path: string, remote: string, url: string) => {
    execFileSync("/usr/bin/git", ["-C", path, "remote", "add", remote, url]);
  };
  const createCheckout = (name: string, url: string) => {
    const path = join(home, "checkouts", name);
    execFileSync("/usr/bin/git", ["init", "--quiet", path]);
    addRemote(path, "origin", url);
    return path;
  };
  const moved = {
    ...input,
    path: createCheckout("moved", repository.cloneUrl),
  };
  const verify = (previousRemote?: string) =>
    command<{
      state: string;
      expectedRemoteKey: string;
      expectedRevision: number;
    }>("verify-source-folder", { ...moved, previousRemote });
  assert.equal((await verify()).state, "needs-owner");
  const preview = await verify(formerUrl);
  assert.equal(preview.state, "repairable");
  assert.equal(preview.expectedRemoteKey, formerPin);
  assert.equal(preview.expectedRevision, 0);
  assert.deepEqual(
    await command("repair-source-folder", {
      ...moved,
      previousRemote: formerUrl,
      expectedRemoteKey: preview.expectedRemoteKey,
      expectedRevision: preview.expectedRevision,
      expectedRepositoryId: repository.id,
    }),
    { state: "connected" },
  );
  assert.equal(recovery.linked, true);
  const vanishedAlias = {
    ...input,
    path: createCheckout("reused-alias", formerUrl),
  };
  await assert.rejects(
    command("connect-source-folder", vanishedAlias),
    /saved Git repository/,
  );
  recovery.unavailable = true;
  const pending = {
    ...input,
    path: createCheckout("verification-pending", repository.cloneUrl),
  };
  await assert.rejects(
    command("connect-source-folder", pending),
    /verify this checkout yet/,
  );
  assert.equal(
    await command("connect-source-folder", moved),
    false,
    "GitHub access failure must not detach an unchanged verified checkout",
  );
  const inaccessibleUrl = `https://github.com/${inaccessibleRemote}.git`;
  const discovered = createCheckout("renamed-again", inaccessibleUrl);
  addRemote(discovered, "upstream", movedAgain.cloneUrl);
  recovery.capabilitiesUnavailable = true;
  await assert.rejects(
    command("connect-source-folder", { projectId, path: discovered }),
    /already in this project/,
  );
  recovery.unavailable = false;
  unavailableRemoteReason = "retry";
  const beforeMatch = matchRequests.length;
  assert.equal(
    await command("connect-source-folder", { projectId, path: discovered }),
    false,
  );
  assert.deepEqual(matchRequests.slice(beforeMatch), [
    inaccessibleRemote,
    movedAgain.fullName,
  ]);
  unavailableRemoteReason = "github-access";
  const inaccessible = createCheckout("inaccessible", inaccessibleUrl);
  addRemote(inaccessible, "upstream", addedRepository.cloneUrl);
  const beforeInconclusive = matchRequests.length;
  await assert.rejects(
    command("connect-source-folder", { projectId, path: inaccessible }),
    /already in this project.*Check your GitHub repository access/,
  );
  assert.deepEqual(matchRequests.slice(beforeInconclusive), [
    inaccessibleRemote,
    addedRepository.fullName,
  ]);
  const matchedDb = database();
  try {
    const value = matchedDb
      .prepare("SELECT value FROM projects WHERE id=?")
      .get(projectId)?.value;
    const saved = JSON.parse(String(value)) as {
      sources: { id: string; path: string }[];
    };
    assert.deepEqual(
      saved.sources.map(({ id, path }) => ({ id, path })),
      [{ id: sourceId, path: await realpath(discovered) }],
      "A moved repository must match the existing source despite a stale catalog and folder name",
    );
  } finally {
    matchedDb.close();
  }
  recovery.unavailable = true;
  const plain = join(home, "checkouts", "offline-plain-folder");
  await mkdir(plain);
  assert.equal(
    await command("connect-source-folder", { projectId, path: plain }),
    true,
    "A plain folder can still connect during an identity and capability outage",
  );
  recovery.capabilitiesUnavailable = false;
  const separate = createCheckout("another", addedRepository.cloneUrl);
  assert.equal(
    await command("connect-source-folder", {
      projectId,
      path: separate,
      separateOnUnavailable: true,
    }),
    true,
    "The project owner can explicitly add a separate local folder while GitHub is unavailable",
  );
  recovery.unavailable = false;
  recovery.registered = [];
  const staleSourceId = randomUUID();
  recovery.unavailableSource = staleSourceId;
  const originalSource = {
    id: sourceId,
    name: "private-repo",
    path: null,
    remoteKey: formerPin,
    repository: { ...movedRepository, revision: 1 },
    repositoryRevision: 1,
  };
  const staleSource = {
    id: staleSourceId,
    name: "linked-stale-alias",
    path: null,
    repository: {
      ...addedRepository,
      revision: 1,
      previousCloneUrls: [movedAgain.cloneUrl],
    },
    repositoryRevision: 1,
  };
  await mac.request({
    action: "setup",
    user,
    url: service,
    projectId,
    path: home,
    sources: [originalSource, staleSource],
  });
  const withStaleAlias = createCheckout("stale-alias", inaccessibleUrl);
  addRemote(withStaleAlias, "upstream", movedAgain.cloneUrl);
  assert.equal(
    (
      await command<{ state: string }>("verify-source-folder", {
        ...input,
        path: withStaleAlias,
      })
    ).state,
    "verified",
    "A cached alternate alias cannot hide a verified match for the selected source",
  );
  const verifyAlternate = (path: string) =>
    command<{
      state: string;
      matchingSource?: { id: string; name: string };
      message?: string;
    }>("verify-source-folder", { projectId, sourceId: staleSourceId, path });
  const expectedAlternate = {
    state: "different",
    matchingSource: { id: sourceId, name: originalSource.name },
  };
  assert.deepEqual(
    await verifyAlternate(withStaleAlias),
    expectedAlternate,
    "Even when verification of the selected source is unavailable, check other linked repositories",
  );
  const setAlternateFolder = (path: string | null) =>
    mac.request({
      action: "setup",
      user,
      url: service,
      projectId,
      path: home,
      sources: [{ ...originalSource, path }, staleSource],
    });
  await setAlternateFolder(withStaleAlias);
  assert.deepEqual(
    await verifyAlternate(withStaleAlias),
    expectedAlternate,
    "An already connected folder can be identified as belonging to another linked source",
  );
  const overlap = join(withStaleAlias, "nested");
  await mkdir(overlap);
  const blocked = await verifyAlternate(overlap);
  assert.equal(blocked.state, "different");
  assert.match(blocked.message ?? "", /already covers this location/);
  assert.equal(blocked.matchingSource, undefined);
  await setAlternateFolder(null);

  const sameName = createCheckout(
    "different/private-repo",
    addedRepository.cloneUrl,
  );
  const connectSameName = (separateOnUnavailable = false) =>
    command("connect-source-folder", {
      projectId,
      path: sameName,
      separateOnUnavailable,
    });
  await assert.rejects(
    connectSameName(),
    /points to a different Git repository/,
  );
  recovery.unavailable = true;
  await assert.rejects(connectSameName(), /already in this project/);
  recovery.role = "member";
  await assert.rejects(connectSameName(true), /already in this project/);
  recovery.role = "owner";
  assert.equal(await connectSameName(true), true);
  recovery.unavailable = false;
  const replacement = createCheckout(
    "replacement/private-repo",
    addedRepository.cloneUrl,
  );
  assert.equal(
    await command("connect-source-folder", { projectId, path: replacement }),
    false,
    "Reconnecting a separate repository must prefer its saved remote over the shared folder name",
  );
  const separateDb = database();
  try {
    const value = separateDb
      .prepare("SELECT value FROM projects WHERE id=?")
      .get(projectId)?.value;
    const saved = JSON.parse(String(value)) as {
      sources: { id: string; name: string; path?: string | null }[];
    };
    assert.equal(saved.sources.length, 2);
    assert.ok(saved.sources.every(({ name }) => name === originalSource.name));
    assert.ok(!saved.sources.find(({ id }) => id === sourceId)?.path);
    assert.equal(
      saved.sources.find(({ id }) => id !== sourceId)?.path,
      await realpath(replacement),
    );
  } finally {
    separateDb.close();
  }
  recovery = undefined;

  await setup();
  const archivedId = randomUUID(),
    archivedSourceId = randomUUID(),
    archivedResourceId = randomUUID();
  const archivedRoot = join(home, "archived-project");
  const archivedFile = join(archivedRoot, "AGENTS.md");
  await mkdir(archivedRoot);
  await writeFile(archivedFile, "Preserve archived project instructions\n");
  const connection = database();
  const local = JSON.parse(
    String(
      connection.prepare("SELECT value FROM projects WHERE id=?").get(projectId)
        ?.value,
    ),
  ) as { role: string };
  local.role = "owner";
  connection
    .prepare("UPDATE projects SET value=? WHERE id=?")
    .run(JSON.stringify(local), projectId);
  const archived = {
    id: archivedId,
    name: "Archived project",
    role: "owner",
    governed: true,
    archivedAt: "2026-11-01T00:00:00Z",
    sources: [{ id: archivedSourceId, name: "archive", path: archivedRoot }],
  };
  const resource = {
    resourceId: archivedResourceId,
    projectId: archivedId,
    sourceId: archivedSourceId,
    kind: "memory",
    source: "shared",
    logicalPath: "instructions/AGENTS.md",
    title: "Archived instructions",
    revision: 1,
    deleted: false,
    files: [],
  };
  connection
    .prepare("INSERT INTO projects VALUES(?,?)")
    .run(archivedId, JSON.stringify(archived));
  connection
    .prepare("INSERT INTO resources VALUES(?,?,?)")
    .run(archivedResourceId, archivedId, JSON.stringify(resource));
  const binding = { base: resource, managed: true, paths: [archivedFile] };
  connection
    .prepare("INSERT INTO bindings VALUES(?,?,?)")
    .run(archivedResourceId, archivedId, JSON.stringify(binding));
  removalCatalog = [
    {
      id: projectId,
      name: "Repository test",
      role: "owner",
      sources: [{ id: sourceId, name: "private-repo" }],
    },
    { ...archived, sources: [{ id: archivedSourceId, name: "archive" }] },
  ];
  await mac.request({
    action: "project",
    operation: "remove-source",
    input: { projectId, sourceId },
  });
  assert.deepEqual(catalogRequests, [
    "/v2/projects?includeArchived=true&projectLifecycle=1",
  ]);
  const savedArchived = JSON.parse(
    String(
      connection
        .prepare("SELECT value FROM projects WHERE id=?")
        .get(archivedId)?.value,
    ),
  ) as { revoked?: boolean };
  assert.notEqual(
    savedArchived.revoked,
    true,
    "Removing another source must not revoke an archived project",
  );
  assert.deepEqual(
    JSON.parse(
      String(
        connection
          .prepare("SELECT value FROM resources WHERE id=?")
          .get(archivedResourceId)?.value,
      ),
    ),
    resource,
  );
  assert.deepEqual(
    JSON.parse(
      String(
        connection
          .prepare("SELECT value FROM bindings WHERE id=?")
          .get(archivedResourceId)?.value,
      ),
    ),
    binding,
  );
  assert.equal(
    await readFile(archivedFile, "utf8"),
    "Preserve archived project instructions\n",
  );
  connection.close();
  console.log(
    "Passed native repository access: daily cache, authorization and scope isolation, clone and attachment retry, transfer repair, reused alias rejection, verification outage and archived project preservation.",
  );
} finally {
  await mac.close();
  await new Promise<void>((done) => server.close(() => done()));
  await rm(home, { recursive: true, force: true });
}
