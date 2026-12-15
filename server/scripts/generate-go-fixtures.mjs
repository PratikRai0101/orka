import { createHash } from "node:crypto";
import { readFileSync, writeFileSync } from "node:fs";
import {
  diffText,
  mergeText,
  canonicalJSON,
  resourceInput,
  sessionCopy,
  relativePath,
  memoryMetadata,
} from "../packages/protocol/dist/index.js";

let seed = 311;
const random = (n) => {
  seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
  return seed % n;
};
const sample = () =>
  Array.from(
    { length: random(10) },
    () => ["a\n", "b\n", "c\n", "\n", "last"][random(5)],
  ).join("");
const merges = Array.from({ length: 600 }, () => {
  const base = sample(),
    current = sample(),
    incoming = sample();
  return {
    base,
    current,
    incoming,
    edits: diffText(base, incoming),
    merged: mergeText(base, current, incoming),
  };
});
const values = [
  null,
  false,
  0,
  -0,
  1e-7,
  1e20,
  1e21,
  "<script>\u2028&\u2029",
  { z: [1, "a", { b: false, a: null }], a: 'quoted"\n\\' },
  { "\ue000": "BMP key", "😀": "astral key" },
];
const canonicals = values.map((value) => ({
  value,
  canonical: canonicalJSON(value),
  hash: createHash("sha256").update(canonicalJSON(value)).digest("hex"),
}));
const cases = [];
const check = (name, schema, value) =>
  cases.push({ name, value, valid: schema.safeParse(value).success });
for (const path of [
  "instructions/AGENTS.md",
  "foo/../bar",
  "/absolute",
  "a\\b",
  "a//b",
  "a\u0000b",
  "a\u0080b",
  "é",
  "a/.",
  ".env",
])
  check("relativePath", relativePath, path);
for (const scope of ["", "src", "a/../b", "a\u0080b", "a//b", "a/", " a"])
  check("memoryMetadata", memoryMetadata, {
    topic: " topic ",
    scope,
    provider: "manual",
  });
for (const provider of [
  "codex",
  "claude",
  "pi",
  "opencode",
  "antigravity",
  "manual",
  "cursor",
  "OpenCode",
  "",
])
  check("memoryMetadata", memoryMetadata, {
    topic: "topic",
    scope: "",
    provider,
  });
const file = {
  path: "content.md",
  hash: "a".repeat(64),
  size: 12,
  executable: false,
};
const resource = {
  resourceId: "12345678-1234-4123-8123-123456789012",
  kind: "memory",
  source: "shared",
  logicalPath: "instructions/AGENTS.md",
  title: "Instructions",
  files: [file],
  deleted: false,
};
for (const change of [
  {},
  { extra: true },
  { logicalPath: "instructions/.git/AGENTS.md" },
  { files: [] },
  { deleted: true },
  { deleted: true, files: [] },
  { source: "claude" },
  { source: "pi" },
  { files: [file, file] },
  { kind: "plan" },
  {
    kind: "skill",
    logicalPath: "tool",
    files: [{ ...file, path: "SKILL.md" }],
  },
  {
    kind: "skill",
    logicalPath: "tool",
    files: [
      { ...file, path: "SKILL.md" },
      { ...file, path: ".env" },
    ],
  },
])
  check("resourceInput", resourceInput, { ...resource, ...change });
const cachedSession = {
  ...resource,
  kind: "session",
  source: "claude",
  logicalPath: "claude/session",
  files: [{ ...file, path: "session.jsonl" }],
};
const piSession = { ...cachedSession, source: "pi", logicalPath: "pi/session" };
for (const candidate of [
  piSession,
  { ...piSession, deleted: true, files: [] },
  {
    ...piSession,
    logicalPath: `copies/${piSession.resourceId}`,
    deleted: true,
    files: [],
  },
  { ...piSession, logicalPath: "copies/wrong-id" },
  { ...piSession, logicalPath: "codex/session" },
  {
    ...piSession,
    files: [...piSession.files, { ...file, path: "lineage/older.jsonl" }],
  },
])
  check("resourceInput", resourceInput, candidate);
for (const source of ["opencode", "antigravity"]) {
  const session = {
    ...cachedSession,
    source,
    logicalPath: `${source}/session`,
  };
  for (const candidate of [
    session,
    { ...session, deleted: true, files: [] },
    { ...session, logicalPath: `copies/${session.resourceId}` },
    { ...session, logicalPath: "pi/session" },
    { ...session, kind: "memory" },
    {
      ...session,
      files: [{ ...file, path: "session.jsonl", executable: true }],
    },
    {
      ...session,
      files: [...session.files, { ...file, path: "lineage/older.jsonl" }],
    },
  ])
    check("resourceInput", resourceInput, candidate);
}
for (const source of ["pi", "opencode", "antigravity"]) {
  const plan = {
    ...resource,
    kind: "plan",
    source,
    logicalPath: `${source}/plans/feature.md`,
  };
  for (const candidate of [
    plan,
    { ...plan, deleted: true, files: [] },
    { ...plan, logicalPath: "claude/plans/feature.md" },
    { ...plan, logicalPath: `${source}/plans/feature.txt` },
    { ...plan, logicalPath: `copies/${plan.resourceId}` },
    { ...plan, files: [file, { ...file, path: "notes.md" }] },
    { ...plan, files: [{ ...file, path: "session.jsonl" }] },
    { ...plan, files: [{ ...file, executable: true }] },
    { ...plan, files: [{ ...file, size: 1_000_001 }] },
    { ...plan, kind: "memory", logicalPath: `${source}/memory.md` },
    {
      ...plan,
      kind: "skill",
      logicalPath: "tool",
      files: [{ ...file, path: "SKILL.md" }],
    },
    {
      ...resource,
      logicalPath: `knowledge/${resource.resourceId}.md`,
      memory: { topic: "topic", scope: "", provider: source },
    },
  ])
    check("resourceInput", resourceInput, candidate);
}
check("resourceInput", resourceInput, {
  ...resource,
  logicalPath: `knowledge/${resource.resourceId}.md`,
  memory: { topic: "topic", scope: "", provider: "cursor" },
});
const copyRequest = {
  version: 2,
  id: resource.resourceId,
  projectId: resource.resourceId,
  deviceId: resource.resourceId,
  resourceId: resource.resourceId,
  expectedRevision: 1,
};
for (const sourceSnapshot of [
  undefined,
  cachedSession,
  { ...cachedSession, files: [] },
  { ...cachedSession, owner: resource.resourceId },
  { ...cachedSession, files: [{ ...file, path: "../session.jsonl" }] },
])
  check("sessionCopy", sessionCopy, {
    ...copyRequest,
    ...(sourceSnapshot === undefined ? {} : { sourceSnapshot }),
  });
const output = "internal/server/testdata/protocol.json";
const origins = [
  "https://EXAMPLE.COM:443",
  "http://LOCALHOST:080",
  "https://BÜCHER.example:8443",
  "https://%65xample.com",
  "https://[0:0:0:0:0:0:0:1]:443",
  "https://[::ffff:192.0.2.128]:8080",
  "https://127.1:8080",
  "https://2130706433:8080",
  "https://0x7f000001:8080",
  "http://127.1",
  "http://2130706433",
  "http://0x7f000001",
  "http://0177.0.0.1",
  "https://github.com:000443/path?query#fragment",
].map((input) => ({ input, origin: new URL(input).origin }));
const bytes =
  JSON.stringify({ merges, canonicals, cases, origins }, null, 2) + "\n";
if (process.argv.includes("--check")) {
  if (readFileSync(output, "utf8") !== bytes)
    throw new Error("Regenerate the Go protocol fixtures.");
} else writeFileSync(output, bytes);
