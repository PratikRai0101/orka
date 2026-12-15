import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import {
  canonicalJSON,
  type Change,
  type ResourceInput,
} from "@portable/protocol";
import { Store, HttpError } from "./bridge/store.js";
import { createApi } from "./bridge/main.js";
import { OrkaReader } from "./bridge/mcp.js";
import { authSettings } from "./bridge/auth.js";
import { Blobs, bytesHash } from "./fixtures/blobs.js";
import { acceptingMemoryResolver } from "./fixtures/memory-fixtures.js";

for (const mode of ["cloud", "self-hosted"]) {
  await test(`${mode} selected sharing preserves permissions, snapshots, reviews and retry identity`, async () => {
    const pool = new Pool({ connectionString: process.env.DATABASE_URL });
    const directory = await mkdtemp(join(tmpdir(), "orka-selected-sharing-"));
    const store = new Store(
      pool,
      new Blobs(directory),
      acceptingMemoryResolver(),
    );
    const owner = randomUUID(),
      member = randomUUID(),
      outsider = randomUUID();
    const otherOwnerDevice = randomUUID();
    const users = new Set<string>([owner, member, outsider]);
    const server = createApi(
      store,
      async (token) => {
        if (!users.has(token))
          throw new HttpError(401, "Invalid native credentials");
        return token;
      },
      undefined,
      authSettings({ DEPLOYMENT_MODE: mode }),
    );
    await new Promise<void>((resolve) =>
      server.listen(0, "127.0.0.1", resolve),
    );
    const address = server.address();
    assert.ok(address && typeof address !== "string");
    const origin = `http://127.0.0.1:${address.port}`;
    const projectId = await store.createProject(
      owner,
      "Selected snapshots",
      true,
    );
    await pool.query("insert into orka.members values($1,$2,'member')", [
      projectId,
      member,
    ]);
    await store.device(owner, owner, "Owner Mac");
    await store.device(owner, otherOwnerDevice, "Second Owner Mac");
    await store.device(member, member, "Member Mac");
    const request = async (
      path: string,
      input: unknown,
      user: string = owner,
      governance = true,
    ) => {
      const response = await fetch(origin + path, {
        method: "POST",
        headers: {
          Authorization: `Bearer ${user}`,
          "Content-Type": "application/json",
          ...(governance ? { "X-Orka-Governance": "1" } : {}),
        },
        body: JSON.stringify(input),
      });
      return { status: response.status, value: await response.json() };
    };
    const post = (input: unknown, user: string = owner, governance = true) =>
      request("/v2/sharing/selected", input, user, governance);
    const reconcile = (
      change: Change,
      user = owner,
      deviceId = change.deviceId,
    ) =>
      request(
        "/v2/sharing/selected/reconcile",
        {
          projectId,
          deviceId,
          id: change.id,
          resourceId: change.resource.resourceId,
          changeHash: bytesHash(Buffer.from(canonicalJSON(change))),
          reviewHash: bytesHash(
            Buffer.from(canonicalJSON({ projectId, change })),
          ),
        },
        user,
      );
    const governance = (action: string, input: object, user = owner) =>
      request(
        "/v2/governance/action",
        { action, input: { projectId, ...input } },
        user,
      );
    const file = async (text: string, path: string, user = owner) => {
      const bytes = Buffer.from(text),
        hash = await store.blobs.put(projectId, bytes);
      await pool.query(
        "insert into orka.blobs values($1,$2,$3) on conflict do nothing",
        [projectId, hash, bytes.length],
      );
      await pool.query(
        "insert into orka.blob_uploads values($1,$2,$3) on conflict do nothing",
        [projectId, hash, user],
      );
      return { path, hash, size: bytes.length, executable: false };
    };
    try {
      const capabilities = await fetch(origin + "/v2/projects/capabilities", {
        headers: { Authorization: `Bearer ${owner}` },
      });
      const supported = await capabilities.json();
      assert.equal(supported.selectedSharing, 1);
      assert.equal(supported.selectedSessionReconcile, 1);
      assert.equal(supported.piSessions, 1);
      let publishedSkill: Change | undefined;
      let skillRevision = 0;
      for (const kind of ["memory", "skill", "plan", "session"] as const) {
        const resourceId = randomUUID();
        const text =
          kind === "session"
            ? JSON.stringify({
                type: "user",
                sessionId: resourceId,
                cwd: "/fixture",
                message: { role: "user", content: "Only this snapshot" },
              }) + "\n"
            : "# Only this selected snapshot";
        const resource: ResourceInput = {
          resourceId,
          kind,
          source: kind === "plan" || kind === "session" ? "codex" : "shared",
          logicalPath:
            kind === "plan"
              ? `codex/files/${resourceId}.md`
              : kind === "session"
                ? `codex/${resourceId}`
                : kind === "memory"
                  ? `knowledge/${resourceId}.md`
                  : `selected-${resourceId}`,
          title: `Selected ${kind}`,
          deleted: false,
          files: [
            await file(
              text,
              kind === "skill"
                ? "SKILL.md"
                : kind === "session"
                  ? "session.jsonl"
                  : "content.md",
            ),
          ],
          ...(kind === "memory"
            ? {
                memory: {
                  topic: `Selected ${resourceId}`,
                  scope: "",
                  provider: "manual",
                  supersedes: [],
                },
              }
            : {}),
        };
        const input: Change = {
          version: 2,
          id: randomUUID(),
          projectId,
          deviceId: owner,
          baseRevision: 0,
          resource,
        };
        const first = await post(input);
        assert.equal(first.status, 200, JSON.stringify(first.value));
        assert.equal(first.value.status, "published");
        assert.deepEqual(
          first.value.receipt.event.resource.files,
          resource.files,
        );
        const retry = await post(input);
        assert.equal(retry.status, 200);
        assert.deepEqual(retry.value, first.value);
        assert.equal(
          (
            await post({
              ...input,
              resource: { ...resource, title: "Different retry" },
            })
          ).status,
          409,
        );
        assert.equal(
          (
            await post(
              { ...input, id: randomUUID(), deviceId: outsider },
              outsider,
            )
          ).status,
          403,
        );
        assert.equal(
          (await post({ ...input, id: randomUUID() }, "read-only-mcp-token"))
            .status,
          401,
        );
        assert.equal(
          (await post({ ...input, id: randomUUID() }, owner, false)).status,
          409,
        );
        if (kind === "skill") {
          publishedSkill = input;
          skillRevision = first.value.receipt.event.resource.revision;
        }
        if (kind === "session") {
          const stale = {
            ...input,
            id: randomUUID(),
            resource: {
              ...resource,
              files: [
                await file(
                  text.replace("Only this snapshot", "Concurrent snapshot"),
                  "session.jsonl",
                ),
              ],
            },
          };
          const conflict = await post(stale);
          assert.equal(conflict.status, 200, JSON.stringify(conflict.value));
          assert.equal(conflict.value.status, "conflict");
          assert.equal(conflict.value.receipt.conflict, true);
          assert.deepEqual(
            conflict.value.receipt.event.resource.files,
            resource.files,
          );
          assert.deepEqual(
            conflict.value.receipt.event.conflicts[0].candidate.files,
            stale.resource.files,
          );
          assert.deepEqual(await reconcile(input), first);
          assert.deepEqual(await reconcile(stale), conflict);
          assert.equal(
            (await reconcile({ ...input, deviceId: otherOwnerDevice })).status,
            409,
          );
          assert.equal((await reconcile(input, member)).status, 403);
          assert.deepEqual(await reconcile(input, member, member), {
            status: 200,
            value: { status: "cancelled" },
          });
          assert.deepEqual(await reconcile(input), first);
          assert.equal(
            (
              await reconcile({
                ...input,
                resource: { ...resource, resourceId: randomUUID() },
              })
            ).status,
            409,
          );
        }
      }

      const selectedSession = async (user = owner): Promise<Change> => {
        const id = randomUUID();
        return {
          version: 2,
          id: randomUUID(),
          projectId,
          deviceId: user,
          baseRevision: 0,
          resource: {
            resourceId: id,
            kind: "session",
            source: "claude",
            logicalPath: `claude/${id}`,
            title: "Selected discussion — café",
            deleted: false,
            files: [
              await file(
                '{"message":{"content":"Discuss the schedule"}}\n',
                "session.jsonl",
                user,
              ),
            ],
          },
        };
      };
      const pending = await selectedSession();
      const cancelled = { status: 200, value: { status: "cancelled" } };
      assert.deepEqual(await reconcile(pending), cancelled);
      assert.deepEqual(await reconcile(pending), cancelled);
      assert.equal(
        (await reconcile({ ...pending, deviceId: otherOwnerDevice })).status,
        409,
      );
      assert.equal((await post(pending)).status, 409);
      assert.equal(
        (await governance("submit", { change: pending })).status,
        409,
      );
      assert.equal(
        (await post({ ...pending, id: randomUUID() })).value.status,
        "published",
      );

      const review = await selectedSession(member);
      const submission = await governance("submit", { change: review }, member);
      assert.equal(submission.status, 200);
      assert.equal(submission.value.status, "pending");
      const awaitingApproval = {
        status: 200,
        value: { status: "approval_required", request: submission.value },
      };
      assert.deepEqual(await reconcile(review, member), awaitingApproval);
      assert.equal(
        (
          await reconcile(
            {
              ...review,
              resource: { ...review.resource, title: "Different selection" },
            },
            member,
          )
        ).status,
        409,
      );
      assert.deepEqual(await reconcile(review, owner, owner), cancelled);
      assert.equal(
        (
          await request(
            "/v2/sessions/reconcile",
            {
              projectId,
              id: review.id,
              deviceId: member,
            },
            member,
          )
        ).status,
        409,
      );
      assert.deepEqual(await reconcile(review, member), awaitingApproval);
      const decision = await governance("decide", {
        id: review.id,
        decision: "approve",
        previewHash: submission.value.previewHash,
        expectedPolicyRevision: submission.value.policyRevision,
      });
      assert.equal(decision.status, 200);
      assert.equal(decision.value.status, "approved");
      assert.deepEqual(await reconcile(review, member), {
        status: 200,
        value: { status: "review_closed", request: decision.value },
      });
      // Exactly one publication or cancellation can win each original ID.
      for (const route of ["direct", "approval"]) {
        const change = await selectedSession();
        const send = () =>
          route === "direct" ? post(change) : governance("submit", { change });
        const [sent, recovered] = await Promise.all([
          send(),
          reconcile(change),
        ]);
        assert.equal(recovered.status, 200);
        if (recovered.value.status === "cancelled") {
          assert.equal(sent.status, 409);
        } else {
          assert.equal(sent.status, 200);
          assert.deepEqual(
            recovered.value,
            route === "direct"
              ? sent.value
              : { status: "approval_required", request: sent.value },
          );
        }
        assert.deepEqual(await reconcile(change), recovered);
      }

      const piId = randomUUID();
      const piFile = (parentId: string | null, content: string) =>
        file(
          [
            { type: "session", version: 3, id: piId, cwd: "/fixture" },
            {
              type: "message",
              id: "root",
              parentId,
              message: { role: "user", content },
            },
          ]
            .map((record) => JSON.stringify(record))
            .join("\n") + "\n",
          "session.jsonl",
        );
      const pi: Change = {
        version: 2,
        id: randomUUID(),
        projectId,
        deviceId: owner,
        baseRevision: 0,
        resource: {
          resourceId: piId,
          kind: "session",
          source: "pi",
          logicalPath: `pi/${piId}`,
          title: "Pi fixture",
          deleted: false,
          files: [await piFile(null, "Saved Pi message")],
        },
      };
      const malformed = {
        ...pi.resource,
        files: [await piFile("absent", "Invalid branch")],
      };
      const rejected = await post({ ...pi, resource: malformed });
      assert.equal(rejected.status, 422);
      assert.equal(rejected.value.error, "Invalid Pi session tree");

      // Reusing the request ID works after validation rejects the transaction.
      const accepted = await post(pi);
      assert.equal(accepted.status, 200, JSON.stringify(accepted.value));
      assert.equal(accepted.value.status, "published");
      const revision = accepted.value.receipt.event.resource.revision;
      const update = await request("/v2/sync/push", {
        ...pi,
        id: randomUUID(),
        baseRevision: revision,
        resource: malformed,
      });
      assert.equal(update.status, 422);
      const reader = new OrkaReader(store, member, origin);
      const fetched = await reader.run("fetch_resource", {
        projectId,
        resourceId: piId,
      });
      assert.match(JSON.stringify(fetched), /Saved Pi message/);

      const copy = {
        version: 2,
        id: randomUUID(),
        projectId,
        deviceId: owner,
        resourceId: piId,
        expectedRevision: revision,
      };
      const cachedCopy = await request("/v2/sessions/copy", {
        ...copy,
        sourceSnapshot: malformed,
      });
      assert.equal(cachedCopy.status, 422);
      const direct = await request("/v2/sessions/copy", copy);
      assert.equal(direct.status, 200, JSON.stringify(direct.value));

      const conflict = await post({
        ...pi,
        id: randomUUID(),
        resource: { ...pi.resource, files: [await piFile(null, "Other turn")] },
      });
      assert.equal(conflict.value.status, "conflict");
      const resolved = await request("/v2/sessions/resolve", {
        ...copy,
        id: randomUUID(),
        expectedRevision: conflict.value.receipt.event.resource.revision,
        conflictId: conflict.value.receipt.event.conflicts[0].id,
        action: "copy",
        selected: "candidate",
      });
      assert.equal(resolved.status, 200, JSON.stringify(resolved.value));
      for (const reply of [direct, resolved]) {
        const { resourceId, kind, source, title, logicalPath, revision } =
          reply.value.event.resource;
        assert.equal(logicalPath, `pi/${resourceId}`);
        const deleted = await request("/v2/sync/push", {
          ...pi,
          id: randomUUID(),
          baseRevision: revision,
          resource: {
            resourceId,
            kind,
            source,
            title,
            logicalPath,
            deleted: true,
            files: [],
          },
        });
        assert.equal(deleted.status, 200, JSON.stringify(deleted.value));
        assert.equal(deleted.value.event.resource.deleted, true);
      }

      assert.ok(publishedSkill);
      assert.equal((await reconcile(publishedSkill)).status, 409);
      await pool.query("insert into orka.resource_access values($1,$2,$3,$4)", [
        projectId,
        publishedSkill.resource.resourceId,
        member,
        { mode: "suggest", canShare: false },
      ]);
      const suggestion: Change = {
        ...publishedSkill,
        id: randomUUID(),
        deviceId: member,
        baseRevision: skillRevision,
        resource: {
          ...publishedSkill.resource,
          files: [await file("# Requested skill update", "SKILL.md", member)],
        },
      };
      const proposed = await post(suggestion, member);
      assert.equal(proposed.status, 200, JSON.stringify(proposed.value));
      assert.equal(proposed.value.status, "approval_required");
      assert.equal(
        proposed.value.request.resourceId,
        suggestion.resource.resourceId,
      );
      assert.equal(proposed.value.request.status, "pending");
      assert.deepEqual((await post(suggestion, member)).value, proposed.value);
      await pool.query(
        "delete from orka.members where project_id=$1 and user_id=$2",
        [projectId, member],
      );
      assert.equal((await post(suggestion, member)).status, 403);
      assert.equal((await reconcile(review, member)).status, 403);
      assert.equal(
        (
          await post({
            ...publishedSkill,
            id: randomUUID(),
            resource: { ...publishedSkill.resource, deleted: true },
          })
        ).status,
        400,
      );
      const secret = await file("SECRET=excluded", ".env");
      assert.equal(
        (
          await post({
            ...publishedSkill,
            id: randomUUID(),
            resource: { ...publishedSkill.resource, files: [secret] },
          })
        ).status,
        400,
      );
    } finally {
      await new Promise<void>((resolve) => server.close(() => resolve()));
      await pool.end();
      await rm(directory, { recursive: true, force: true });
    }
  });
}
