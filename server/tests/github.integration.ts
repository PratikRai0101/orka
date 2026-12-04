import test from "node:test";
import assert from "node:assert/strict";
import { createHash, createHmac, randomBytes, randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import { Store } from "./bridge/store.js";
import { Blobs } from "./fixtures/blobs.js";
import { createApi } from "./bridge/main.js";
import { authSettings } from "./bridge/auth.js";
import { GitHubRepositories, githubSettings } from "./bridge/github.js";

for (const mode of ["cloud", "self-hosted"] as const)
  await test(`GitHub repository lifecycle over HTTP/PostgreSQL (${mode})`, async () => {
    const pool = new Pool({ connectionString: process.env.DATABASE_URL });
    const directory = await mkdtemp(join(tmpdir(), "orka-github-"));
    const store = new Store(pool, new Blobs(directory));
    const owner = randomUUID(),
      member = randomUUID(),
      outsider = randomUUID();
    const allowed = new Set(["fixture-owner"]);
    let beforeRepository: (() => Promise<void>) | undefined;
    let deviceCounter = 0,
      deviceExchanges = 0,
      refreshes = 0;
    const tokens = new Map<string, string>();
    const repo = {
      id: 4242,
      full_name: "fixtures/private-repo",
      default_branch: "main",
      private: true,
    };
    const moved = { ...repo, id: 5151, full_name: "transferred/local-repo" };
    const oldRemote = "fixtures/local-repo";
    let oldRemoteReused = false;
    let movedStatus = 200;
    let movedTokenStatus = 200;
    let refreshStatus = 200;
    const json = (value: unknown, status = 200) =>
      new Response(JSON.stringify(value), {
        status,
        headers: { "Content-Type": "application/json" },
      });
    const provider: typeof fetch = async (input, init) => {
      const url = new URL(String(input));
      const data = init?.body ? JSON.parse(String(init.body)) : {};
      const auth = new Headers(init?.headers)
        .get("Authorization")
        ?.replace("Bearer ", "");
      if (url.pathname === "/login/device/code")
        return json({
          device_code: `device-${++deviceCounter}`,
          user_code: "ABCD-EFGH",
          verification_uri: "https://github.com/login/device",
          expires_in: 900,
          interval: 5,
        });
      if (url.pathname === "/login/oauth/access_token") {
        if (data.grant_type === "refresh_token" && refreshStatus !== 200)
          return json({}, refreshStatus);
        if (data.grant_type !== "refresh_token") deviceExchanges++;
        const identity =
          data.grant_type === "refresh_token"
            ? tokens.get(data.refresh_token)
            : data.device_code === "device-1"
              ? "fixture-owner"
              : "fixture-member";
        assert.ok(identity);
        if (data.grant_type === "refresh_token") {
          tokens.delete(data.refresh_token);
          refreshes++;
        }
        const access = `fixture-access-${randomUUID()}`,
          refresh = `fixture-refresh-${randomUUID()}`;
        tokens.set(access, identity);
        tokens.set(refresh, identity);
        return json({
          access_token: access,
          refresh_token: refresh,
          expires_in: 28800,
        });
      }
      if (
        url.pathname.startsWith("/applications/") &&
        init?.method === "DELETE"
      )
        return new Response(null, { status: 204 });
      const identity = auth ? tokens.get(auth) : undefined;
      if (
        !identity &&
        !moved.private &&
        url.pathname === `/repos/${moved.full_name}`
      )
        return json(moved);
      if (!identity) return json({}, 401);
      if (url.pathname === "/user")
        return json({
          id: identity === "fixture-owner" ? 101 : 102,
          login: identity,
        });
      if (url.pathname === "/user/installations")
        return json({
          total_count: 51,
          installations: [{ id: 17, account: { login: "fixtures" } }],
        });
      if (url.pathname === "/user/installations/17/repositories")
        return json({
          total_count: allowed.has(identity) ? 1 : 0,
          repositories: allowed.has(identity) ? [repo] : [],
        });
      if (url.pathname === "/repositories/4242") {
        await beforeRepository?.();
        return allowed.has(identity) ? json(repo) : json({}, 404);
      }
      if (url.pathname === `/repos/${oldRemote}`) {
        if (oldRemoteReused)
          return json({ ...moved, id: 9191, full_name: oldRemote });
        return new Response(null, {
          status: 301,
          headers: { Location: "https://api.github.com/repositories/5151" },
        });
      }
      if (
        url.pathname === `/repos/${moved.full_name}` ||
        url.pathname === "/repositories/5151"
      )
        return movedTokenStatus === 200
          ? json(moved, movedStatus)
          : json({}, movedTokenStatus);
      if (url.pathname === "/repos/fixtures/private-repo") return json(repo);
      return json({}, 404);
    };
    const settings = {
      enabled: true,
      clientId: "fixture-client",
      clientSecret: "fixture-secret",
      appSlug: "fixture-orka",
      encryptionKey: randomBytes(32),
      webhookSecret: "fixture-webhook-".repeat(4),
    };
    const github = new GitHubRepositories(store, settings, provider);
    const server = createApi(
      store,
      async (token) => token,
      undefined,
      { ...authSettings({}), mode },
      github,
    );
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const base = `http://127.0.0.1:${address.port}`;
    const api = async (
      action: string,
      input: unknown = {},
      user: string = owner,
    ) => {
      const response = await fetch(`${base}/v2/github/action`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${user}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: JSON.stringify({ action, input }),
      });
      return { status: response.status, value: await response.json() };
    };
    const connect = async (user: string) => {
      const started = await api("begin", {}, user);
      assert.equal(started.status, 200);
      assert.ok(!("device_code" in started.value));
      assert.equal(
        (await api("poll", { id: started.value.id }, outsider)).status,
        410,
      );
      assert.equal(
        (await api("poll", { id: started.value.id }, user)).value.pending,
        true,
      );
      await pool.query(
        "update orka.github_authorizations set next_poll_at=now()-interval '1 second' where id=$1",
        [started.value.id],
      );
      const result = await api("poll", { id: started.value.id }, user);
      assert.equal(result.status, 200);
      assert.equal(result.value.connected, true);
      assert.ok(!JSON.stringify(result.value).includes("fixture-access"));
      const exchanges = deviceExchanges;
      const retried = await api("poll", { id: started.value.id }, user);
      assert.equal(retried.status, 200);
      assert.deepEqual(
        retried.value,
        result.value,
        "retrying a lost completion response must retain this attempt's identity",
      );
      assert.equal(
        deviceExchanges,
        exchanges,
        "completed attempts must not consume the device code again",
      );
      assert.equal(
        (await api("poll", { id: started.value.id }, outsider)).status,
        410,
        "completion responses must remain bound to the initiating Orka account",
      );
      return started.value.id as string;
    };
    try {
      const projectId = await store.createProject(
        owner,
        "GitHub integration",
        true,
      );
      const legacyClient = await fetch(`${base}/v2/github/action`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${owner}`,
          "Content-Type": "application/json",
        },
        body: JSON.stringify({ action: "requests", input: { projectId } }),
      });
      assert.equal(legacyClient.status, 409);
      assert.match((await legacyClient.json()).error, /Update Orka/);
      await pool.query("insert into orka.members values($1,$2,'member')", [
        projectId,
        member,
      ]);
      assert.equal(
        (await fetch(`${base}/v2/instance`).then((r) => r.json())).repositories
          .github,
        1,
      );
      assert.equal(
        (
          await api(
            "clone-credentials",
            { projectId, sourceId: randomUUID() },
            outsider,
          )
        ).status,
        403,
      );
      const ownerAuthorization = await connect(owner);
      await connect(member);
      await pool.query(
        "update orka.github_authorizations set expires_at=now()-interval '1 second' where id=$1",
        [ownerAuthorization],
      );
      assert.equal(
        (await api("poll", { id: ownerAuthorization })).status,
        410,
        "completed attempts must expire without disconnecting the account",
      );
      assert.equal((await api("status")).value.connected, true);
      const encrypted = (
        await pool.query(
          "select credentials from orka.github_connections where user_id=$1",
          [owner],
        )
      ).rows[0].credentials;
      assert.ok(!encrypted.includes("fixture-access"));
      assert.equal((await api("installations")).value.nextPage, 2);
      assert.equal(
        (await api("repositories", { installationId: "17" }, member)).value
          .items.length,
        0,
      );
      assert.equal(
        (await api("add-source", { projectId, repositoryId: "4242" }, member))
          .status,
        403,
      );
      const added = await api("add-source", {
        projectId,
        repositoryId: "4242",
      });
      assert.equal(added.status, 200);
      const sourceId = added.value.sourceId;
      assert.equal(
        (await api("add-source", { projectId, repositoryId: "4242" })).status,
        409,
      );
      const localSourceId = randomUUID();
      const localSource = await fetch(`${base}/v2/projects/sources`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${owner}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: JSON.stringify({
          projectId,
          sources: [{ id: localSourceId, name: "Existing local checkout" }],
        }),
      });
      assert.equal(localSource.status, 200);
      assert.equal(
        (
          await api("bind", {
            projectId,
            sourceId: localSourceId,
            repositoryId: "4242",
            expectedRevision: 0,
          })
        ).status,
        409,
        "the same repository cannot be bound to another source in the project",
      );
      const source = { projectId, sourceId };
      const unpinned = await api("verify-source", {
        ...source,
        remote: "fixtures/private-repo",
      });
      assert.equal(unpinned.value.state, "verified");
      assert.equal(unpinned.value.remoteKey, null);
      assert.equal(
        (await api("access", source, member)).value.state,
        "access_unavailable",
      );
      assert.equal(
        (await api("clone-credentials", source, member)).status,
        403,
      );
      assert.equal(
        (
          await api(
            "bind",
            { ...source, repositoryId: "4242", expectedRevision: 1 },
            member,
          )
        ).status,
        403,
      );
      const requested = await api(
        "request-access",
        { ...source, reason: "Need to work on the repository" },
        member,
      );
      assert.equal(requested.status, 200);
      assert.equal(
        (await api("request-access", { ...source, reason: "Retry" }, member))
          .value.id,
        requested.value.id,
      );
      assert.equal(
        (await api("requests", { projectId }, outsider)).status,
        403,
      );
      let pending = (await api("requests", { projectId })).value.items[0];
      assert.equal(pending.githubLogin, "fixture-member");
      assert.equal(pending.canReview, true);
      assert.equal(
        (
          await api("review", {
            projectId,
            id: pending.id,
            expectedRevision: pending.revision,
            status: "verified",
            note: "Cannot bypass GitHub",
          })
        ).status,
        400,
      );
      assert.equal(
        (
          await api(
            "review",
            {
              projectId,
              id: pending.id,
              expectedRevision: pending.revision,
              status: "waiting_on_github",
              note: "Ask GitHub administrator",
            },
            member,
          )
        ).status,
        403,
      );
      assert.equal(
        (
          await api("review", {
            projectId,
            id: pending.id,
            expectedRevision: pending.revision,
            status: "waiting_on_github",
            note: "Ask GitHub administrator",
          })
        ).status,
        200,
      );
      assert.equal(
        (
          await api("review", {
            projectId,
            id: pending.id,
            expectedRevision: pending.revision,
            status: "rejected",
            note: "Stale review",
          })
        ).status,
        409,
      );
      assert.equal(
        (await api("clone-credentials", source, member)).status,
        403,
      );
      allowed.add("fixture-member");
      assert.equal((await api("access", source, member)).value.state, "ready");
      pending = (await api("requests", { projectId }, member)).value.items[0];
      assert.equal(pending.status, "verified");
      assert.equal(pending.canReview, false);
      const clone = await api("clone-credentials", source, member);
      assert.equal(clone.status, 200);
      assert.ok(tokens.get(clone.value.token) === "fixture-member");
      assert.equal(
        clone.value.repository.cloneUrl,
        "https://github.com/fixtures/private-repo.git",
      );
      beforeRepository = async () => {
        await pool.query(
          "update orka.source_repositories set revision=2 where project_id=$1 and source_id=$2",
          [projectId, sourceId],
        );
      };
      assert.equal(
        (await api("clone-credentials", source)).status,
        412,
        "a link change during GitHub verification must not issue credentials",
      );
      beforeRepository = undefined;
      await pool.query(
        "update orka.source_repositories set revision=1 where project_id=$1 and source_id=$2",
        [projectId, sourceId],
      );
      beforeRepository = async () => {
        await pool.query(
          "delete from orka.members where project_id=$1 and user_id=$2",
          [projectId, member],
        );
      };
      assert.equal(
        (await api("clone-credentials", source, member)).status,
        403,
        "membership revoked during verification must not issue credentials",
      );
      beforeRepository = undefined;
      await pool.query("insert into orka.members values($1,$2,'member')", [
        projectId,
        member,
      ]);
      await pool.query(
        "update orka.github_connections set expires_at=now()-interval '1 second' where user_id=$1",
        [owner],
      );
      await Promise.all([
        api("repositories", { installationId: "17" }),
        api("repositories", { installationId: "17" }),
      ]);
      assert.equal(refreshes, 1, "refresh rotation is serialized per account");
      const sourcePin = async (remoteKey?: string, target = source) => {
        const response = await fetch(`${base}/v2/projects/action`, {
          method: "POST",
          headers: {
            Authorization: `Bearer ${owner}`,
            "Content-Type": "application/json",
            "X-Orka-Governance": "1",
          },
          body: JSON.stringify({
            action: remoteKey ? "set-source-remote" : "reset-source-remote",
            ...target,
            ...(remoteKey ? { remoteKey } : {}),
          }),
        });
        assert.equal(response.status, 200);
        assert.equal((await response.json()).remoteKey, remoteKey ?? null);
      };
      const remoteKey = (name: string) =>
        createHash("sha256")
          .update(`orka-remote-v1:github.com/${name}`)
          .digest("hex");
      const capabilities = await fetch(`${base}/v2/projects/capabilities`, {
        headers: { Authorization: `Bearer ${owner}` },
      }).then((r) => r.json());
      assert.equal(capabilities.sourceRepositoryRecovery, 1);

      const legacySource = { projectId, sourceId: localSourceId };
      const legacyPin = remoteKey(oldRemote);
      await sourcePin(legacyPin, legacySource);
      const previewInput = {
        ...legacySource,
        remote: moved.full_name,
        previousRemote: oldRemote,
      };
      const repairInput = {
        ...previewInput,
        expectedRemoteKey: legacyPin,
        expectedRevision: 0,
        expectedRepositoryId: String(moved.id),
      };
      assert.equal(
        (
          await api("verify-source", {
            ...previewInput,
            remote: "https://github.com/fixtures/local-repo",
          })
        ).status,
        400,
      );
      assert.equal(
        (
          await api("verify-source", {
            ...legacySource,
            remote: moved.full_name,
          })
        ).value.state,
        "needs-owner",
      );
      assert.equal(
        (await api("verify-source", previewInput, member)).value.state,
        "needs-owner",
      );
      assert.equal(
        (await api("repair-source", repairInput, member)).status,
        403,
      );
      assert.equal(
        (await api("verify-source", previewInput, outsider)).status,
        403,
      );
      movedStatus = 503;
      assert.deepEqual((await api("verify-source", previewInput)).value, {
        state: "unavailable",
        reason: "retry",
      });
      movedStatus = 404;
      assert.deepEqual((await api("repair-source", repairInput)).value, {
        state: "unavailable",
        reason: "github-access",
      });
      movedStatus = 200;
      assert.equal(
        (
          await api("verify-source", {
            ...previewInput,
            remote: "fixtures/private-repo",
          })
        ).value.state,
        "different",
      );
      const preview = await api("verify-source", previewInput);
      assert.equal(preview.value.state, "repairable");
      assert.equal(preview.value.repository.id, "5151");
      assert.equal(preview.value.bindingRevision, 0);
      assert.equal(
        (
          await api("repair-source", {
            ...repairInput,
            expectedRepositoryId: "9191",
          })
        ).status,
        409,
      );
      assert.equal(
        (await api("repair-source", { ...repairInput, expectedRevision: 1 }))
          .status,
        409,
      );
      assert.equal(
        (
          await api("repair-source", {
            ...repairInput,
            expectedRemoteKey: remoteKey("fixtures/different"),
          })
        ).status,
        409,
      );
      const [repair, retry] = await Promise.all([
        api("repair-source", repairInput),
        api("repair-source", repairInput),
      ]);
      assert.equal(repair.status, 200);
      assert.deepEqual(repair, retry);
      assert.equal(repair.value.state, "verified");
      assert.equal(repair.value.bindingRevision, 1);
      assert.equal(repair.value.remoteKey, legacyPin);
      assert.deepEqual(repair.value.repository.previousCloneUrls, [
        `https://github.com/${oldRemote}.git`,
      ]);
      assert.equal(
        (
          await api(
            "verify-source",
            { ...legacySource, remote: moved.full_name },
            member,
          )
        ).value.state,
        "verified",
      );
      oldRemoteReused = true;
      assert.equal(
        (await api("verify-source", { ...legacySource, remote: oldRemote }))
          .value.state,
        "different",
      );
      const duplicateSource = { projectId, sourceId: randomUUID() };
      const registered = await fetch(`${base}/v2/projects/sources`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${owner}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: JSON.stringify({
          projectId,
          sources: [
            { id: duplicateSource.sourceId, name: "Duplicate local source" },
          ],
        }),
      });
      assert.equal(registered.status, 200);
      await sourcePin(remoteKey(moved.full_name), duplicateSource);
      assert.equal(
        (
          await api("verify-source", {
            ...duplicateSource,
            remote: moved.full_name,
          })
        ).status,
        409,
      );
      moved.full_name = "transferred/renamed-again";
      const matchMoved = await api(
        "match-source",
        { projectId, remote: moved.full_name },
        member,
      );
      assert.deepEqual(matchMoved.value, {
        state: "matched",
        sourceId: legacySource.sourceId,
      });
      assert.deepEqual(
        (
          await api(
            "match-source",
            { projectId, remote: "fixtures/absent" },
            member,
          )
        ).value,
        { state: "unavailable", reason: "github-access" },
      );
      assert.ok(
        (
          await api(
            "match-source",
            { projectId, remote: moved.full_name },
            outsider,
          )
        ).status >= 400,
      );
      const refreshed = await api(
        "verify-source",
        { ...legacySource, remote: moved.full_name },
        member,
      );
      assert.equal(refreshed.value.repository.fullName, moved.full_name);
      assert.equal(refreshed.value.bindingRevision, 1);
      assert.ok(
        refreshed.value.repository.previousCloneUrls.includes(
          `https://github.com/${oldRemote}.git`,
        ),
      );
      const movedCheckout = { ...legacySource, remote: moved.full_name };
      moved.private = false;
      for (const status of [404, 429]) {
        movedTokenStatus = status;
        const publicLookup = await api("verify-source", movedCheckout, member);
        assert.equal(
          publicLookup.value.state,
          "verified",
          `token status ${status}`,
        );
        assert.equal(publicLookup.value.repository.id, String(moved.id));
      }
      moved.private = true;
      for (const [status, reason] of [
        [404, "github-access"],
        [429, "retry"],
      ] as const) {
        movedTokenStatus = status;
        const privateLookup = await api("verify-source", movedCheckout, member);
        assert.deepEqual(privateLookup.value, { state: "unavailable", reason });
      }
      movedTokenStatus = 200;

      await pool.query(
        "update orka.github_connections set expires_at=now()-interval '1 second' where user_id=$1",
        [member],
      );
      refreshStatus = 503;
      moved.private = false;
      assert.equal(
        (await api("verify-source", movedCheckout, member)).value.state,
        "verified",
        "a failed refresh can still verify a public repository anonymously",
      );
      moved.private = true;
      assert.deepEqual(
        (await api("verify-source", movedCheckout, member)).value,
        {
          state: "unavailable",
          reason: "retry",
        },
      );
      refreshStatus = 200;

      const originalPin = remoteKey("fixtures/private-repo");
      await sourcePin(originalPin);
      repo.full_name = "fixtures/renamed-private-repo";
      assert.equal((await api("access", source)).value.state, "ready");
      const catalogSource = async () => {
        const catalog = await fetch(`${base}/v2/projects`, {
          headers: {
            Authorization: `Bearer ${owner}`,
            "X-Orka-Governance": "1",
          },
        }).then((r) => r.json());
        return catalog
          .find((p: { id: string }) => p.id === projectId)
          .sources.find((item: { id: string }) => item.id === sourceId);
      };
      const renamed = (await catalogSource()).repository;
      assert.equal(renamed.id, "4242");
      assert.equal(renamed.fullName, "fixtures/renamed-private-repo");
      assert.deepEqual(renamed.previousCloneUrls, [
        "https://github.com/fixtures/private-repo.git",
      ]);
      for (let rename = 0; rename < 10; rename++) {
        repo.full_name = `fixtures/renamed-private-repo-${rename}`;
        assert.equal((await api("access", source)).value.state, "ready");
      }
      repo.full_name = "Fixtures/Rebound-Private-Repo";
      const rebound = await api("bind", {
        ...source,
        expectedRevision: 1,
        repositoryId: "4242",
      });
      assert.equal(
        rebound.status,
        200,
        "a same-repository rebind honors the historical pin",
      );
      const reboundSource = await catalogSource();
      assert.equal(reboundSource.remoteKey, originalPin);
      assert.equal(reboundSource.repository.previousCloneUrls.length, 10);
      assert.deepEqual(
        rebound.value.repository.previousCloneUrls,
        reboundSource.repository.previousCloneUrls,
        "the bind receipt carries the aliases needed for immediate desktop validation",
      );
      assert.ok(
        reboundSource.repository.previousCloneUrls.includes(
          "https://github.com/fixtures/private-repo.git",
        ),
        "the pinned clone URL survives the bounded rename history",
      );
      const unlink = await api("unlink", { ...source, expectedRevision: 2 });
      assert.equal(unlink.status, 200);
      assert.deepEqual(unlink.value, { repository: null, revision: 3 });
      await sourcePin();
      const wrongPin = remoteKey("fixtures/other-repository");
      await sourcePin(wrongPin);
      assert.equal(
        (
          await api("bind", {
            ...source,
            expectedRevision: 0,
            repositoryId: "4242",
          })
        ).status,
        409,
      );
      const bind = { ...source, expectedRevision: 3, repositoryId: "4242" };
      const conflicting = await api("bind", bind);
      assert.equal(conflicting.status, 409);
      assert.match(conflicting.value.error, /saved Git repository/);
      const unlinked = await catalogSource();
      assert.equal(unlinked.remoteKey, wrongPin);
      assert.equal(unlinked.repository, null);
      assert.equal(unlinked.repositoryRevision, 3);

      await sourcePin();
      await sourcePin(remoteKey("fixtures/rebound-private-repo"));
      assert.equal((await api("bind", bind)).status, 200);
      assert.equal(
        (await api("clone-credentials", source, member)).value.bindingRevision,
        4,
      );
      const payload = Buffer.from(
        JSON.stringify({ action: "revoked", sender: { id: 102 } }),
      );
      const delivery = randomUUID();
      const webhook = (signature: string) =>
        fetch(`${base}/integrations/github/webhook`, {
          method: "POST",
          headers: {
            "X-GitHub-Delivery": delivery,
            "X-GitHub-Event": "github_app_authorization",
            "X-Hub-Signature-256": signature,
          },
          body: payload,
        });
      assert.equal((await webhook("wrong")).status, 401);
      assert.equal((await webhook("sha256=" + "é".repeat(64))).status, 401);
      const signature = `sha256=${createHmac("sha256", settings.webhookSecret).update(payload).digest("hex")}`;
      assert.equal((await webhook(signature)).status, 200);
      assert.equal((await webhook(signature)).status, 200);
      assert.equal((await api("status", {}, member)).value.connected, false);
      assert.deepEqual(
        (await api("verify-source", movedCheckout, member)).value,
        {
          state: "unavailable",
          reason: "github-sign-in",
        },
      );
      moved.private = false;
      assert.equal(
        (await api("verify-source", movedCheckout, member)).value.state,
        "verified",
      );
      assert.equal(
        (await api("access", source, member)).value.state,
        "not_connected",
      );
      const mergedSourceId = randomUUID();
      await pool.query(
        "insert into orka.project_sources(project_id,id,name) values($1,$2,'Historic source')",
        [projectId, mergedSourceId],
      );
      await pool.query(
        "insert into orka.source_repositories select project_id,$3,repository,revision from orka.source_repositories where project_id=$1 and source_id=$2",
        [projectId, sourceId, mergedSourceId],
      );
      const merged = await fetch(`${base}/v2/projects/sources/merge`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${owner}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: JSON.stringify({
          projectId,
          sourceId: mergedSourceId,
          targetSourceId: sourceId,
        }),
      });
      assert.equal(merged.status, 200);
      const matched = () =>
        api("match-source", { projectId, remote: "fixtures/private-repo" });
      assert.deepEqual((await matched()).value, { state: "matched", sourceId });
      const removed = await fetch(`${base}/v2/projects/sources/remove`, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${owner}`,
          "Content-Type": "application/json",
          "X-Orka-Governance": "1",
        },
        body: JSON.stringify(source),
      });
      assert.equal(removed.status, 200);
      assert.equal(
        (await api("clone-credentials", source)).status,
        409,
        "a removed source must not issue clone credentials",
      );
      assert.equal(
        (
          await api("bind", {
            ...source,
            expectedRevision: 5,
            repositoryId: "4242",
          })
        ).status,
        409,
        "a removed source cannot be linked again",
      );
      assert.deepEqual((await matched()).value, { state: "no-match" });
      const replacement = await api("add-source", {
        projectId,
        repositoryId: "4242",
      });
      assert.equal(replacement.status, 200);
      assert.notEqual(
        replacement.value.sourceId,
        sourceId,
        "removing a source releases the repository for a fresh connection",
      );
      const replacementSource = {
        projectId,
        sourceId: replacement.value.sourceId,
      };
      assert.equal(
        (await api("unlink", { ...replacementSource, expectedRevision: 1 }))
          .status,
        200,
      );
      assert.equal(
        (
          await api("bind", {
            ...replacementSource,
            expectedRevision: 2,
            repositoryId: "4242",
          })
        ).status,
        200,
      );
      assert.equal(
        (await api("unlink", { ...replacementSource, expectedRevision: 3 }))
          .status,
        200,
      );
      const remote = "fixtures/private-repo";
      const expectedRemoteKey = remoteKey(remote);
      await sourcePin(expectedRemoteKey, replacementSource);
      const previewReplacement = { ...replacementSource, remote };
      assert.equal(
        (await api("verify-source", previewReplacement)).value.state,
        "repairable",
      );
      const repairedReplacement = await api("repair-source", {
        ...previewReplacement,
        previousRemote: remote,
        expectedRevision: 4,
        expectedRepositoryId: "4242",
        expectedRemoteKey,
      });
      assert.equal(
        repairedReplacement.status,
        200,
        JSON.stringify(repairedReplacement.value),
      );
      assert.deepEqual((await matched()).value, {
        state: "matched",
        sourceId: replacement.value.sourceId,
      });
      const historicalBinding = await pool.query(
        "select repository->>'id' as id from orka.source_repositories where project_id=$1 and source_id=$2",
        [projectId, mergedSourceId],
      );
      assert.equal(historicalBinding.rows[0].id, "4242");
      assert.equal((await api("disconnect")).status, 200);
      assert.equal((await api("status")).value.connected, false);
      assert.ok(
        Number(
          (
            await pool.query(
              "select count(*) as count from orka.repository_events where project_id=$1",
              [projectId],
            )
          ).rows[0].count,
        ) >= 4,
      );
      await pool.query("delete from orka.projects where id=$1", [projectId]);
    } finally {
      await pool.query(
        "delete from orka.github_connections where user_id=any($1::uuid[])",
        [[owner, member]],
      );
      await pool.query(
        "delete from orka.github_authorizations where user_id=any($1::uuid[])",
        [[owner, member]],
      );
      await new Promise<void>((resolve) => server.close(() => resolve()));
      await pool.end();
      await rm(directory, { recursive: true, force: true });
    }
  });

await test("GitHub configuration stays optional and validates enabled credentials", () => {
  assert.equal(githubSettings({}).enabled, false);
  assert.throws(() => githubSettings({ GITHUB_REPOS_ENABLED: "true" }));
  const common = {
    GITHUB_REPOS_ENABLED: "true",
    GITHUB_CLIENT_ID: "Iv1fixture",
    GITHUB_CLIENT_SECRET: "same-secret",
    GITHUB_REPOS_APP_SLUG: "orka-development",
    GITHUB_REPOS_TOKEN_KEY: "ab".repeat(32),
    GITHUB_REPOS_WEBHOOK_SECRET: "test-secret".repeat(4),
  };
  assert.equal(githubSettings(common).clientId, "Iv1fixture");
  assert.throws(() =>
    githubSettings({ ...common, GITHUB_CLIENT_ID: "old-oauth-client" }),
  );
  assert.throws(() =>
    githubSettings({ ...common, GITHUB_REPOS_TOKEN_KEY: "short" }),
  );
});
