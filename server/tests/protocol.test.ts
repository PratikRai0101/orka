import test from "node:test";
import assert from "node:assert/strict";
import { randomUUID } from "node:crypto";
import { readFile } from "node:fs/promises";
import {
  mergeText,
  resourceInput,
  relativePath,
  memoryMetadata,
  blobLinksRequest,
  blobLinksResponse,
  cliConnectionList,
  cliCredentialStatus,
  cliHandoffRequest,
  cliHandoffResponse,
  cliLoginRequest,
  cliLoginResponse,
  hostedMCPConnectionList,
  hostedMCPConnectionProjectsUpdate,
  hostedMCPServer,
  hostedMCPToolContract,
  knowledgeRoleChangeInput,
  knowledgeRolesConfirmInput,
  privateCloudSettings,
  privateCloudSettingsUpdate,
  projectJoinResponse,
  syncHeartbeatRequest,
  syncHeartbeatResponse,
  syncReportRequest,
  syncReportResponse,
  credentialRefusal,
  intakeReceipt,
  intakeReceiptsResponse,
  intakeSummary,
} from "@portable/protocol";
await test("curated knowledge scopes match native project-relative paths", () => {
  for (const scope of ["", "services/legacy worker", "apps/api"])
    assert.equal(
      memoryMetadata.safeParse({ topic: "Runtime", scope, provider: "manual" })
        .success,
      true,
    );
  for (const scope of [
    ".",
    "..",
    "/root",
    "a/./b",
    "a//b",
    "a/../b",
    "a\\b",
    "a\u0000b",
    "a\nb",
  ])
    assert.equal(
      memoryMetadata.safeParse({ topic: "Runtime", scope, provider: "manual" })
        .success,
      false,
    );
});
await test("memory attribution names each supported assistant or a manual entry", () => {
  const metadata = (provider?: string) =>
    memoryMetadata.safeParse({ topic: "Runtime", scope: "", provider }).success;
  for (const provider of [
    "codex",
    "claude",
    "pi",
    "opencode",
    "antigravity",
    "manual",
  ])
    assert.equal(metadata(provider), true, provider);
  for (const provider of ["cursor", "OpenCode", "shared", "", undefined])
    assert.equal(metadata(provider), false, String(provider));
});
await test("plans require a provider path and one bounded non-executable Markdown file", () => {
  for (const source of ["codex", "claude", "pi", "opencode", "antigravity"]) {
    const plan = {
      resourceId: randomUUID(),
      kind: "plan",
      source,
      logicalPath: `${source}/files/feature.md`,
      title: "Feature plan",
      files: [
        {
          path: "content.md",
          hash: "a".repeat(64),
          size: 100,
          executable: false,
        },
      ],
      deleted: false,
    };
    assert.equal(resourceInput.safeParse(plan).success, true);
    assert.equal(
      resourceInput.safeParse({ ...plan, files: [], deleted: true }).success,
      true,
    );
    for (const override of [
      { source: "shared" },
      { logicalPath: "other/feature.md" },
      { logicalPath: `${source}/files/feature.json` },
      { logicalPath: `${source}/files/../secret.md` },
      { logicalPath: `copies/${plan.resourceId}` },
      { files: [...plan.files, ...plan.files] },
      { files: [plan.files[0], { ...plan.files[0], path: "notes.md" }] },
      { files: [{ ...plan.files[0], path: "other.md" }] },
      { files: [{ ...plan.files[0], path: "session.jsonl" }] },
      { files: [{ ...plan.files[0], executable: true }] },
      { files: [{ ...plan.files[0], size: 1_000_001 }] },
    ])
      assert.equal(
        resourceInput.safeParse({ ...plan, ...override }).success,
        false,
      );
  }
});
await test("knowledge role changes name a contributor or a consumer for each seat", () => {
  const userId = randomUUID();
  const confirm = {
    projectId: randomUUID(),
    expectedPolicyRevision: 2,
    operationId: randomUUID(),
    conversionHash: "a".repeat(64),
    roles: [{ userId, knowledgeRole: "consumer" }],
  };
  assert.equal(knowledgeRolesConfirmInput.safeParse(confirm).success, true);
  for (const override of [
    { roles: [{ userId, knowledgeRole: "reader" }] },
    { roles: [{ userId }] },
    { conversionHash: "A".repeat(64) },
    { owner: userId },
  ])
    assert.equal(
      knowledgeRolesConfirmInput.safeParse({ ...confirm, ...override }).success,
      false,
    );
  const change = {
    projectId: confirm.projectId,
    expectedPolicyRevision: 3,
    userId,
    knowledgeRole: "contributor",
  };
  assert.equal(knowledgeRoleChangeInput.safeParse(change).success, true);
  assert.equal(
    knowledgeRoleChangeInput.safeParse({ ...change, knowledgeRole: "owner" })
      .success,
    false,
  );
});
await test("Pi, OpenCode and Antigravity share sessions and plans but no memories or skills", () => {
  const resourceId = randomUUID();
  const file = (path: string, executable = false) => ({
    path,
    hash: "a".repeat(64),
    size: 100,
    executable,
  });
  const messages = (resource: object) =>
    resourceInput.safeParse(resource).error?.issues.map((i) => i.message) ?? [];
  for (const [source, label] of [
    ["pi", "Pi"],
    ["opencode", "OpenCode"],
    ["antigravity", "Antigravity"],
  ]) {
    const session = {
      resourceId,
      kind: "session",
      source,
      logicalPath: `${source}/${resourceId}`,
      title: "Session",
      files: [file("session.jsonl")],
      deleted: false,
    };
    assert.deepEqual(messages(session), []);
    for (const override of [
      { logicalPath: `claude/${resourceId}` },
      { files: [file("session.jsonl"), file("lineage/older.jsonl")] },
      { files: [file("session.jsonl", true)] },
      { files: [file("content.md")] },
    ])
      assert.ok(
        messages({ ...session, ...override }).includes(
          `Invalid ${label} session bundle`,
        ),
        `${source}: ${JSON.stringify(override)}`,
      );
    for (const override of [
      {
        kind: "memory",
        logicalPath: `${source}/memory.md`,
        files: [file("content.md")],
      },
      {
        kind: "memory",
        logicalPath: `knowledge/${resourceId}.md`,
        files: [file("content.md")],
        memory: { topic: "Runtime", scope: "", provider: source },
      },
      { kind: "skill", logicalPath: "tool", files: [file("SKILL.md")] },
    ])
      assert.ok(
        messages({ ...session, ...override }).includes(
          `${label} resources must be sessions or plans`,
        ),
        `${source}: ${override.kind} ${override.logicalPath}`,
      );
  }
});
await test("three-way line merging preserves independent additions, deletions, and replacements", () => {
  assert.equal(mergeText("a\nb\nc\n", "A\nb\nc\n", "a\nb\nC\n"), "A\nb\nC\n");
  assert.equal(mergeText("a\nb\nc\n", "a\nc\n", "a\nb\nc\nd\n"), "a\nc\nd\n");
  assert.equal(mergeText("a\nb\nc\n", "A\nB\nc\n", "a\nb\nC\n"), "A\nB\nC\n");
  assert.equal(
    mergeText("a\nb\nc\n", "A\nextra\nc\n", "a\nb\nC\n"),
    "A\nextra\nC\n",
  );
  assert.equal(mergeText("", "first\n", "later\n"), "later\n");
});
await test("overlapping edits use server acceptance order and preserve unrelated lines", () => {
  assert.equal(
    mergeText("a\nb\nc\n", "first\nB\nc\n", "later\nb\nc\n"),
    "later\nB\nc\n",
  );
  assert.equal(mergeText("a\nb\nc\n", "a\nB\nc\n", "a\nc\n"), "a\nc\n");
  assert.equal(mergeText("a\nb\nc\n", "a\nc\n", "a\nB\nc\n"), "a\nB\nc\n");
  assert.equal(
    mergeText("a\nb\n", "a\nfirst\nb\n", "a\nlater\nb\n"),
    "a\nlater\nb\n",
  );
  assert.equal(
    mergeText("a\nb\nc\n", "X\nY\nZ\nnew\n", "a\nB\nc\n"),
    "X\nB\nZ\nnew\n",
  );
});
await test("protocol rejects unsafe and ambiguous packages", () => {
  for (const path of ["../x", "a/../x", "/x", "a\\x", "a//x", "a/./x"])
    assert.equal(relativePath.safeParse(path).success, false);
  const file = {
    path: "SKILL.md",
    hash: "a".repeat(64),
    size: 10,
    executable: false,
  };
  const resource = {
    resourceId: randomUUID(),
    kind: "skill",
    source: "shared",
    logicalPath: "test",
    title: "test",
    files: [file],
    deleted: false,
  };
  assert.equal(resourceInput.safeParse(resource).success, true);
  for (const path of [
    ".env",
    "scripts/.env.production",
    "config/local.env",
    ".ENV.local",
    ".env.example",
  ]) {
    const protectedFile = { ...file, path };
    const result = resourceInput.safeParse({
      ...resource,
      files: [file, protectedFile],
    });
    assert.ok(!result.success, path);
    assert.ok(
      result.error.issues.some(
        (issue) =>
          issue.message === "Environment files cannot be shared in skills",
      ),
      path,
    );
  }
  for (const path of ["references/environment.md", "scripts/setup.sh"])
    assert.equal(
      resourceInput.safeParse({ ...resource, files: [file, { ...file, path }] })
        .success,
      true,
      path,
    );
  assert.equal(
    resourceInput.safeParse({ ...resource, files: [file, file] }).success,
    false,
  );
  assert.equal(
    resourceInput.safeParse({ ...resource, deleted: true }).success,
    false,
  );
  assert.equal(
    resourceInput.safeParse({
      ...resource,
      kind: "memory",
      logicalPath: "instructions/.git/config",
      files: [{ ...file, path: "content.md" }],
    }).success,
    false,
  );
});
await test("blob links fixture matches the protocol", async () => {
  const fixture = JSON.parse(
    await readFile(
      new URL(
        import.meta.resolve("@portable/protocol/fixtures/blob-links.json"),
      ),
      "utf8",
    ),
  );
  assert.deepEqual(blobLinksRequest.parse(fixture.request), fixture.request);
  assert.deepEqual(blobLinksResponse.parse(fixture.response), fixture.response);
  for (const request of fixture.invalidRequests)
    assert.equal(blobLinksRequest.safeParse(request).success, false);
  const hashes = Array.from({ length: 201 }, (_, i) =>
    i.toString(16).padStart(64, "0"),
  );
  for (const [count, success] of [
    [200, true],
    [201, false],
  ] as const)
    assert.equal(
      blobLinksRequest.safeParse({
        ...fixture.request,
        hashes: hashes.slice(0, count),
      }).success,
      success,
    );
  // Clients parse the answer, so a field added later doesn't break them.
  const [link] = fixture.response.links;
  assert.equal(
    blobLinksResponse.safeParse({
      ...fixture.response,
      links: [{ ...link, addedLater: true }],
      addedLater: true,
    }).success,
    true,
  );
});
await test("thencee CLI sign-in fixture matches the protocol", async () => {
  const fixture = JSON.parse(
    await readFile(
      new URL(
        import.meta.resolve("@portable/protocol/fixtures/cli-login.json"),
      ),
      "utf8",
    ),
  );
  assert.deepEqual(
    cliLoginRequest.parse(fixture.loginRequest),
    fixture.loginRequest,
  );
  assert.deepEqual(
    cliLoginResponse.parse(fixture.loginResponse),
    fixture.loginResponse,
  );
  assert.deepEqual(
    cliCredentialStatus.parse(fixture.credentialStatus),
    fixture.credentialStatus,
  );
  assert.deepEqual(
    cliConnectionList.parse(fixture.connectionList),
    fixture.connectionList,
  );
  assert.deepEqual(
    hostedMCPServer.parse(fixture.hostedMcpServer),
    fixture.hostedMcpServer,
  );
  // thenceePackage is absent until the operator names a package.
  const { url } = fixture.hostedMcpServer;
  assert.deepEqual(hostedMCPServer.parse({ url, cliLogin: false }), {
    url,
    cliLogin: false,
  });
  for (const thenceePackage of ["", "Thencee", "thencee; id", "thencee@$(id)"])
    assert.equal(
      hostedMCPServer.safeParse({ ...fixture.hostedMcpServer, thenceePackage })
        .success,
      false,
    );
  // Clients parse the connections list and the instance's server, so a field
  // added later doesn't break them.
  const [connection] = fixture.connectionList.items;
  const later = {
    ...fixture.connectionList,
    items: [
      {
        ...connection,
        cliLogins: [{ ...connection.cliLogins[0], addedLater: true }],
      },
    ],
  };
  assert.equal(cliConnectionList.safeParse(later).success, true);
  assert.equal(
    hostedMCPServer.safeParse({ ...fixture.hostedMcpServer, addedLater: true })
      .success,
    true,
  );
  // thencee's answers, and the grant in them, accept later fields too.
  const grant = { ...fixture.loginResponse.grant, addedLater: true };
  assert.equal(
    cliLoginResponse.safeParse({
      ...fixture.loginResponse,
      grant,
      addedLater: true,
    }).success,
    true,
  );
  assert.equal(
    cliCredentialStatus.safeParse({
      ...fixture.credentialStatus,
      grant,
      addedLater: true,
    }).success,
    true,
  );
  assert.equal(
    cliHandoffResponse.safeParse({
      ...fixture.handoffResponse,
      addedLater: true,
    }).success,
    true,
  );
  for (const request of fixture.invalidLoginRequests)
    assert.equal(cliLoginRequest.safeParse(request).success, false);
  assert.equal(
    cliLoginRequest.parse({ ...fixture.loginRequest, label: "  laptop  " })
      .label,
    "laptop",
  );
  assert.deepEqual(
    cliHandoffRequest.parse(fixture.handoffRequest),
    fixture.handoffRequest,
  );
  assert.deepEqual(
    cliHandoffResponse.parse(fixture.handoffResponse),
    fixture.handoffResponse,
  );
  for (const request of fixture.invalidHandoffRequests)
    assert.equal(cliHandoffRequest.safeParse(request).success, false);
});
await test("sync request fixture matches the protocol", async () => {
  const fixture = JSON.parse(
    await readFile(
      new URL(import.meta.resolve("@portable/protocol/fixtures/sync.json")),
      "utf8",
    ),
  );
  assert.deepEqual(
    syncHeartbeatRequest.parse(fixture.heartbeatRequest),
    fixture.heartbeatRequest,
  );
  assert.deepEqual(
    syncHeartbeatResponse.parse(fixture.heartbeatResponse),
    fixture.heartbeatResponse,
  );
  for (const request of fixture.invalidHeartbeatRequests)
    assert.equal(syncHeartbeatRequest.safeParse(request).success, false);
  assert.deepEqual(
    syncReportRequest.parse(fixture.reportRequest),
    fixture.reportRequest,
  );
  assert.deepEqual(
    syncReportResponse.parse(fixture.reportResponse),
    fixture.reportResponse,
  );
  for (const request of fixture.invalidReportRequests)
    assert.equal(syncReportRequest.safeParse(request).success, false);
});
await test("intake fixture matches the protocol", async () => {
  const fixture = JSON.parse(
    await readFile(
      new URL(import.meta.resolve("@portable/protocol/fixtures/intake.json")),
      "utf8",
    ),
  );
  assert.deepEqual(
    intakeReceiptsResponse.parse(fixture.receipts),
    fixture.receipts,
  );
  assert.deepEqual(
    syncHeartbeatResponse.parse(fixture.heartbeatResponse),
    fixture.heartbeatResponse,
  );
  for (const summary of fixture.summaries)
    assert.deepEqual(intakeSummary.parse(summary), summary);
  for (const refusal of fixture.refusals)
    assert.deepEqual(credentialRefusal.parse(refusal), refusal);
  for (const receipt of fixture.invalidReceipts)
    assert.equal(intakeReceipt.safeParse(receipt).success, false);
  for (const refusal of fixture.invalidRefusals)
    assert.equal(credentialRefusal.safeParse(refusal).success, false);
  // A heartbeat answer without receipts, as older servers send, still parses.
  const older = { ...fixture.heartbeatResponse };
  delete older.receipts;
  assert.deepEqual(syncHeartbeatResponse.parse(older), older);
});
await test("Only me settings fixture matches the protocol", async () => {
  const fixture = JSON.parse(
    await readFile(
      new URL(
        import.meta
          .resolve("@portable/protocol/fixtures/private-cloud-settings.json"),
      ),
      "utf8",
    ),
  );
  for (const settings of [fixture.defaults, fixture.settings])
    assert.deepEqual(privateCloudSettings.parse(settings), settings);
  // Servers before itemCapture answer with allowMcpRead only.
  assert.equal(
    privateCloudSettings.safeParse({ allowMcpRead: true }).success,
    false,
  );
  for (const update of fixture.updates)
    assert.deepEqual(privateCloudSettingsUpdate.parse(update), update);
  for (const update of fixture.invalidUpdates)
    assert.equal(privateCloudSettingsUpdate.safeParse(update).success, false);
});
await test("compatibility docs count the frozen Hosted MCP tools", async () => {
  const docs = await readFile(
    new URL("../docs/compatibility.md", import.meta.url),
    "utf8",
  );
  const paragraph = docs
    .split("\n\n")
    .find((text) => text.includes("`hostedMCPToolContract`:"))
    ?.replace(/\s+/g, " ");
  assert.ok(paragraph);
  const named = (status: string) =>
    hostedMCPToolContract
      .filter((tool) => tool.status === status)
      .map((tool) => tool.name);
  // A word boundary keeps 27 from matching 127.
  assert.match(
    paragraph,
    new RegExp(`\\b${named("canonical").length} canonical tools\\b`),
  );
  assert.match(paragraph, new RegExp(`\\b${named("alias").length} aliases\\b`));
  for (const name of [...named("alias"), ...named("reserved")])
    assert.ok(paragraph.includes(`\`${name}\``), name);
});
await test("a join returns the project, the seat's role and assistant access", () => {
  const joined = {
    id: randomUUID(),
    name: "Release notes",
    knowledgeRole: "consumer",
    hostedMcpEnabled: false,
  };
  assert.deepEqual(projectJoinResponse.parse(joined), joined);
  assert.equal(
    projectJoinResponse.safeParse({ ...joined, knowledgeRole: null }).success,
    true,
  );
  for (const override of [
    { knowledgeRole: "owner" },
    { hostedMcpEnabled: 1 },
    { name: undefined },
    { id: "project" },
  ])
    assert.equal(
      projectJoinResponse.safeParse({ ...joined, ...override }).success,
      false,
    );
  // Servers before browser join returned only the ID.
  assert.equal(projectJoinResponse.safeParse({ id: joined.id }).success, false);
});
await test("choosing a connection's projects sends its complete list", () => {
  const update = {
    action: "update_projects",
    id: randomUUID(),
    projectIds: [randomUUID(), randomUUID()],
  };
  assert.deepEqual(hostedMCPConnectionProjectsUpdate.parse(update), update);
  assert.equal(
    hostedMCPConnectionProjectsUpdate.safeParse({ ...update, projectIds: [] })
      .success,
    true,
  );
  for (const override of [
    { action: "set_project_access" },
    { id: "connection" },
    { projectIds: ["project"] },
    { projectIds: Array.from({ length: 101 }, () => randomUUID()) },
    // Each project is listed once, whatever its case.
    { projectIds: [update.projectIds[0], update.projectIds[0]] },
    { projectIds: [update.projectIds[0], update.projectIds[0].toUpperCase()] },
    { connectionId: update.id },
  ])
    assert.equal(
      hostedMCPConnectionProjectsUpdate.safeParse({ ...update, ...override })
        .success,
      false,
    );
  // The connections list names the projects the owner can choose.
  const project = {
    id: randomUUID(),
    name: "Release notes",
    role: "member",
    knowledgeRole: null,
    sources: [{ id: randomUUID(), name: "api" }],
  };
  const list = {
    items: [],
    serverUrl: "https://orka.example.test/mcp/hosted",
    cliLoginAvailable: false,
    ownedProjects: [],
  };
  assert.deepEqual(
    hostedMCPConnectionList.parse({ ...list, projects: [project] }).projects,
    [project],
  );
  assert.equal(
    hostedMCPConnectionList.safeParse({
      ...list,
      projects: [{ ...project, role: "viewer" }],
    }).success,
    false,
  );
  // Servers before browser join leave the list out.
  assert.equal(hostedMCPConnectionList.safeParse(list).success, true);
});
