import assert from "node:assert/strict";
import { readFile, readdir } from "node:fs/promises";
import { test } from "node:test";

const folder = "plugins/orka/skills";
const skills = await Promise.all(
  (await readdir(folder, { withFileTypes: true }))
    .filter((entry) => entry.isDirectory())
    .map(async ({ name }) => ({
      name,
      text: await readFile(`${folder}/${name}/SKILL.md`, "utf8"),
    })),
);

// hostedMCPToolContract in the exported server's protocol package
// (server/packages/protocol/src/hosted-mcp-tools.ts), as generated for Go.
// The vendored desktop protocol package doesn't include it.
const hosted = (
  JSON.parse(
    await readFile("server/internal/server/hosted-mcp-tools.json", "utf8"),
  ) as { name: string; status: string }[]
)
  .filter((tool) => tool.status !== "reserved")
  .map((tool) => tool.name);

// Every tool the local connector serves. plugin_mcp_tests.rs checks that this
// list is exactly what plugin_mcp::tools() returns.
const native = await readFile(
  "apps/mac/src-tauri/src/plugin_mcp_tests.rs",
  "utf8",
);
const local = [
  ...native.matchAll(/^ {4}\("([^"]+)", "[^"]+", "[TF]{4}"\),$/gm),
].map((match) => match[1]);
const declared = /const EXPECTED: \[\(&str, &str, &str\); (\d+)\]/.exec(native);

// Backticked values in the skills that are named like tools but aren't tools.
const values = new Set([
  ...skills.map(({ name }) => name),
  "approval_required",
  "review_closed",
  "save-candidate",
]);

// Each paragraph, with the heading it sits under.
const paragraphs = (text: string) => {
  let heading = "";
  return text.split(/\n\s*\n/).map((block) => {
    if (block.startsWith("#")) heading = block;
    return { heading, block };
  });
};

// Each sentence, with the heading it sits under.
const sentences = (text: string) =>
  paragraphs(text).flatMap(({ heading, block }) =>
    block.split(/(?<=[.!?])\s+/).map((sentence) => ({ heading, sentence })),
  );

await test("each tool a plugin skill names is served by Hosted MCP or the local connector", () => {
  assert.equal(skills.length, 5);
  assert.ok(hosted.includes("get_profile"));
  assert.ok(declared, "plugin_mcp_tests.rs no longer declares EXPECTED");
  assert.equal(local.length, Number(declared[1]));
  const known = new Set([...hosted, ...local]);
  const unknown = skills.flatMap(({ name, text }) =>
    [...text.matchAll(/`([a-z]+(?:[_-][a-z]+)+)`/g)]
      .map((match) => match[1])
      .filter((tool) => !values.has(tool) && !known.has(tool))
      .map((tool) => `${name}: ${tool}`),
  );
  assert.deepEqual(
    unknown,
    [],
    "Name only tools that Hosted MCP or the local connector serves, or add the value to values.",
  );
});

await test("plugin skills say which transport serves a tool that only one of them has", () => {
  const transports = [
    {
      says: /local connector/i,
      only: local.filter((tool) => !hosted.includes(tool)),
    },
    {
      says: /Hosted MCP/,
      only: hosted.filter((tool) => !local.includes(tool)),
    },
  ];
  const problems = skills.flatMap(({ name, text }) =>
    paragraphs(text).flatMap(({ heading, block }) =>
      transports
        .filter(({ says }) => !says.test(`${heading}\n${block}`))
        .flatMap(({ only }) =>
          only.filter((tool) => block.includes(`\`${tool}\``)),
        )
        .map((tool) => `${name}: ${tool}`),
    ),
  );
  assert.deepEqual(
    problems,
    [],
    "Name the transport that serves each of these tools in its paragraph or heading.",
  );
});

await test("plugin skills check the connection with get_profile on Hosted MCP before the local connector's get_connection_status", () => {
  assert.ok(!hosted.includes("get_connection_status"));
  const problems = skills.flatMap(({ name, text }) => {
    const all = sentences(text);
    const checks = all.filter(({ sentence }) =>
      sentence.includes("`get_connection_status`"),
    );
    if (checks.length === 0) return [];
    const first = all.indexOf(checks[0]);
    const unconditional = checks
      .filter(
        ({ heading, sentence }) =>
          !/local connector/i.test(`${heading}\n${sentence}`),
      )
      .map(({ sentence }) => `${name}: ${sentence}`);
    const hostedFirst = all
      .slice(0, first)
      .some(
        ({ heading, sentence }) =>
          sentence.includes("`get_profile`") &&
          `${heading}\n${sentence}`.includes("Hosted MCP"),
      );
    return hostedFirst
      ? unconditional
      : [...unconditional, `${name}: no Hosted MCP get_profile step first`];
  });
  assert.deepEqual(
    problems,
    [],
    "Start with get_profile on Hosted MCP, and call get_connection_status only on the local connector.",
  );
});
