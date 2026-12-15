import test from "node:test";
import assert from "node:assert/strict";
import { execFileSync } from "node:child_process";
import { randomUUID } from "node:crypto";
import { mkdtemp, rm } from "node:fs/promises";
import { tmpdir } from "node:os";
import { join } from "node:path";
import { Pool } from "pg";
import {
  defaultProjectRules,
  type Change,
  type Event,
  type ProjectRules,
  type Receipt,
  type ReviewRequest,
} from "@portable/protocol";
import { Store } from "./bridge/store.js";
import { createApi } from "./bridge/main.js";
import { OrkaReader } from "./bridge/mcp.js";
import { Blobs, bytesHash } from "./fixtures/blobs.js";
import { acceptingMemoryResolver } from "./fixtures/memory-fixtures.js";

const assistants = ["pi", "opencode", "antigravity"] as const;
const memberSuggests: ProjectRules = {
  ...defaultProjectRules,
  memory: { mode: "suggest", canShare: false, create: "suggest" },
  plan: { mode: "suggest", canShare: false, create: "suggest" },
};

await test("Pi, OpenCode and Antigravity attribute memories and share plans through sync, review and the connector", async () => {
  const pool = new Pool({ connectionString: process.env.DATABASE_URL });
  const directory = await mkdtemp(join(tmpdir(), "orka-assistant-sources-"));
  const store = new Store(
    pool,
    new Blobs(directory),
    acceptingMemoryResolver(),
  );
  const owner = randomUUID(),
    member = randomUUID();
  const project = await store.createProject(owner, "Assistant sources");
  await pool.query("insert into orka.members values($1,$2,'member')", [
    project,
    member,
  ]);
  await store.device(owner, owner, "Owner Mac");
  await store.device(member, member, "Member Mac");
  const server = createApi(store, async (token) => token);
  await new Promise<void>((done) => server.listen(0, "127.0.0.1", done));
  const address = server.address();
  assert.ok(address && typeof address !== "string");
  const origin = `http://127.0.0.1:${address.port}`;
  const api = async <T = Record<string, unknown>>(
    path: string,
    input?: unknown,
    user: string = owner,
  ) => {
    const response = await fetch(origin + path, {
      method: input === undefined ? "GET" : "POST",
      headers: {
        Authorization: `Bearer ${user}`,
        "Content-Type": "application/json",
        "X-Orka-Governance": "1",
      },
      body: input === undefined ? undefined : JSON.stringify(input),
    });
    return { status: response.status, value: (await response.json()) as T };
  };
  const action = <T = Record<string, unknown>>(
    user: string,
    name: string,
    input: Record<string, unknown> = {},
  ) =>
    api<T>(
      "/v2/governance/action",
      { action: name, input: { projectId: project, ...input } },
      user,
    );
  const upload = async (text: string, user: string) => {
    const bytes = Buffer.from(text),
      hash = bytesHash(bytes);
    const response = await fetch(`${origin}/v2/blobs/${project}/${hash}`, {
      method: "PUT",
      headers: { Authorization: `Bearer ${user}`, "X-Orka-Governance": "1" },
      body: bytes,
    });
    assert.equal(response.status, 200);
    return { path: "content.md", hash, size: bytes.length, executable: false };
  };
  const change = (user: string, resource: Change["resource"]): Change => ({
    version: 2,
    id: randomUUID(),
    projectId: project,
    deviceId: user,
    baseRevision: 0,
    resource,
  });
  const memory = async (
    user: string,
    provider: (typeof assistants)[number],
    text: string,
  ) => {
    const resourceId = randomUUID();
    return change(user, {
      resourceId,
      kind: "memory",
      source: "shared",
      logicalPath: `knowledge/${resourceId}.md`,
      title: `${provider} decision`,
      memory: {
        topic: `${provider} decision`,
        scope: "",
        provider,
        supersedes: [],
      },
      files: [await upload(text, user)],
      deleted: false,
    });
  };
  const plan = async (
    user: string,
    source: (typeof assistants)[number],
    text: string,
  ) =>
    change(user, {
      resourceId: randomUUID(),
      kind: "plan",
      source,
      logicalPath: `${source}/plans/${randomUUID()}.md`,
      title: `${source} plan`,
      files: [await upload(text, user)],
      deleted: false,
    });
  const reader = new OrkaReader(store, owner, origin);
  const call = async (name: string, input: object) =>
    (await reader.run(name, { projectId: project, ...input })) as Record<
      string,
      unknown
    >;
  try {
    const capabilities = (await api("/v2/projects/capabilities")).value;
    assert.equal(capabilities.assistantSources, 1);
    // ORKA_ASSISTANT_PLANS is off here. It advises desktops; the plans below
    // are accepted without it.
    assert.equal(capabilities.assistantPlans, undefined);
    const activated = await action<{ policyRevision: number }>(
      owner,
      "activate",
      { expectedPolicyRevision: 0, rules: memberSuggests },
    );
    assert.equal(activated.status, 200, JSON.stringify(activated.value));
    const policyRevision = activated.value.policyRevision;
    const pull = async () => {
      const pulled = await api<{ events: Event[]; hasMore: boolean }>(
        `/v2/sync/pull?projectId=${project}&cursor=0&governance=1&policyRevision=${policyRevision}`,
      );
      assert.equal(pulled.status, 200, JSON.stringify(pulled.value));
      assert.equal(pulled.value.hasMore, false);
      return new Map(
        pulled.value.events.map((event) => [
          event.resource.resourceId,
          event.resource,
        ]),
      );
    };
    const approve = async (request: ReviewRequest) =>
      action<ReviewRequest>(owner, "decide", {
        id: request.id,
        previewHash: request.previewHash,
        expectedPolicyRevision: policyRevision,
        decision: "approve",
      });

    for (const assistant of assistants) {
      const remembered = await memory(
        owner,
        assistant,
        `Release from the ${assistant} runner.\n`,
      );
      const memoryReceipt = await api<Receipt>("/v2/sync/push", remembered);
      assert.equal(
        memoryReceipt.status,
        200,
        `${assistant}: ${JSON.stringify(memoryReceipt.value)}`,
      );
      assert.equal(
        memoryReceipt.value.event.resource.memory?.provider,
        assistant,
      );

      const planText = `# ${assistant} plan\n\nDraft step\n`;
      const planned = await plan(owner, assistant, planText);
      const planReceipt = await api<Receipt>("/v2/sync/push", planned);
      assert.equal(
        planReceipt.status,
        200,
        `${assistant}: ${JSON.stringify(planReceipt.value)}`,
      );
      const planId = planned.resource.resourceId;
      const selectedPlan = await plan(
        owner,
        assistant,
        `# Selected ${assistant} plan\n`,
      );
      const selected = await api<{ status: string }>(
        "/v2/sharing/selected",
        selectedPlan,
      );
      assert.equal(selected.status, 200, JSON.stringify(selected.value));
      assert.equal(selected.value.status, "published", assistant);

      const suggestedMemory = await memory(
        member,
        assistant,
        `Review the ${assistant} checklist.\n`,
      );
      const suggestedPlan = await plan(
        member,
        assistant,
        `# Suggested ${assistant} plan\n`,
      );
      for (const suggestion of [suggestedMemory, suggestedPlan]) {
        assert.equal(
          (await api("/v2/sync/push", suggestion, member)).status,
          403,
          `${assistant} ${suggestion.resource.kind}`,
        );
        const request = await action<ReviewRequest>(member, "submit", {
          change: suggestion,
        });
        assert.equal(
          request.status,
          200,
          `${assistant} ${suggestion.resource.kind}: ${JSON.stringify(request.value)}`,
        );
        const decided = await approve(request.value);
        assert.equal(
          decided.value.status,
          "approved",
          `${assistant} ${suggestion.resource.kind}: ${JSON.stringify(decided.value)}`,
        );
      }

      const synced = await pull();
      for (const stored of [remembered, suggestedMemory])
        assert.equal(
          synced.get(stored.resource.resourceId)?.memory?.provider,
          assistant,
        );
      for (const stored of [planned, selectedPlan, suggestedPlan]) {
        const resource = synced.get(stored.resource.resourceId);
        assert.equal(resource?.source, assistant);
        assert.equal(resource?.logicalPath, stored.resource.logicalPath);
        assert.deepEqual(resource?.files, stored.resource.files);
      }

      const fetched = await call("fetch_resource", { resourceId: planId });
      assert.equal(fetched.text, planText);
      assert.equal(fetched.provider, assistant);
      const context = JSON.stringify(await call("get_project_context", {}));
      for (const stored of [remembered, suggestedMemory, planned])
        assert.ok(context.includes(stored.resource.resourceId), assistant);
      const found = await call("search_resources", {
        kinds: ["plan"],
        query: `${assistant} plan`,
      });
      assert.ok(JSON.stringify(found).includes(planId), assistant);
      const updated = await call("update_plan", {
        resourceId: planId,
        requestId: randomUUID(),
        expectedRevision: planReceipt.value.event.revision,
        text: `# ${assistant} plan\n\nReviewed step\n`,
      });
      assert.equal(updated.status, "published", JSON.stringify(updated));
      const history = await call("get_resource_history", {
        resourceId: planId,
      });
      const revisions = history.items as { revision: number }[];
      assert.equal(revisions.length, 2);
      const comparison = await call("compare_revisions", {
        resourceId: planId,
        fromRevision: planReceipt.value.event.revision,
        toRevision: revisions[0].revision,
      });
      assert.ok(JSON.stringify(comparison).includes("Reviewed step"));
      const current = (await pull()).get(planId);
      assert.equal(current?.source, assistant);
      assert.equal(current?.revision, revisions[0].revision);

      const file = planned.resource.files[0];
      const knowledge = (resource: object) => {
        const resourceId = randomUUID();
        return {
          ...remembered.resource,
          resourceId,
          logicalPath: `knowledge/${resourceId}.md`,
          ...resource,
        };
      };
      const native = (resource: object) => ({
        ...planned.resource,
        resourceId: randomUUID(),
        logicalPath: `${assistant}/plans/${randomUUID()}.md`,
        ...resource,
      });
      const session = (files: object[]) =>
        native({
          kind: "session",
          logicalPath: `${assistant}/${randomUUID()}`,
          files,
        });
      const snapshot = { ...file, path: "session.jsonl" };
      const push = (resource: object) =>
        api<{ error: string }>("/v2/sync/push", {
          ...planned,
          id: randomUUID(),
          resource,
        });
      for (const [reason, resource] of Object.entries({
        "unknown provider": knowledge({
          memory: { ...remembered.resource.memory, provider: "cursor" },
        }),
        "curated memory": knowledge({ source: assistant }),
        memory: native({
          kind: "memory",
          logicalPath: `${assistant}/memory.md`,
        }),
        skill: native({
          kind: "skill",
          logicalPath: `tool-${randomUUID()}`,
          files: [{ ...file, path: "SKILL.md" }],
        }),
        "plan under another source": native({
          logicalPath: `claude/plans/${randomUUID()}.md`,
        }),
        "plan with an extra file": native({
          files: [file, { ...file, path: "notes.md" }],
        }),
        "executable plan": native({ files: [{ ...file, executable: true }] }),
        "session with lineage": session([
          snapshot,
          { ...file, path: "lineage/older.jsonl" },
        ]),
        "session without its snapshot": session([file]),
      })) {
        const rejected = await push(resource);
        assert.deepEqual(
          rejected,
          { status: 400, value: { error: "Invalid request" } },
          `${assistant}: ${reason}`,
        );
      }
      // A session from these sources is still decoded before it is stored.
      assert.equal((await push(session([snapshot]))).status, 422, assistant);

      const removed = await api<Receipt>("/v2/sync/push", {
        ...planned,
        id: randomUUID(),
        baseRevision: revisions[0].revision,
        resource: { ...planned.resource, files: [], deleted: true },
      });
      assert.equal(
        removed.status,
        200,
        `${assistant}: ${JSON.stringify(removed.value)}`,
      );
      const tombstone = (await pull()).get(planId);
      assert.equal(tombstone?.deleted, true);
      assert.equal(tombstone?.source, assistant);
      assert.equal(tombstone?.revision, removed.value.event.revision);
      await assert.rejects(
        call("fetch_resource", { resourceId: planId }),
        /Source unavailable/,
      );
      const remaining = JSON.stringify(await call("get_project_context", {}));
      assert.ok(!remaining.includes(planId), assistant);
      assert.ok(remaining.includes(remembered.resource.resourceId), assistant);
    }
  } finally {
    await new Promise<void>((done) => server.close(() => done()));
    await pool.end();
    await rm(directory, { recursive: true, force: true });
  }
});

await test(
  "assistantPlans is advertised only when ORKA_ASSISTANT_PLANS is on",
  { timeout: 120_000 },
  () => {
    assert.ok(process.env.DATABASE_URL);
    execFileSync(
      "go",
      [
        "test",
        "-race",
        "-count=1",
        "-run",
        "^TestAssistantPlansCapabilityPostgres$",
        "./internal/server",
      ],
      {
        env: { ...process.env, TEST_DATABASE_URL: process.env.DATABASE_URL },
        stdio: "inherit",
      },
    );
  },
);
