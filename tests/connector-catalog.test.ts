import assert from "node:assert/strict";
import test from "node:test";
import { orkaTools } from "@portable/protocol/mcp";
import { catalogEntry } from "../scripts/connector-catalog.mjs";

const zodLike = (json: object) => ({ toJSONSchema: () => json });
const input = { type: "object", properties: {}, additionalProperties: false };
const output = {
  type: "object",
  properties: { items: { type: "array" } },
  required: ["items"],
};

await test("protocol tools without an output schema keep the current catalog shape", () => {
  assert.deepEqual(
    catalogEntry({
      name: "list_projects",
      description: "List projects",
      scope: "orka.read",
      schema: zodLike(input),
    }),
    {
      name: "list_projects",
      description: "List projects",
      scope: "orka.read",
      inputSchema: input,
    },
  );
});

await test("protocol output schemas are copied as outputSchema", () => {
  for (const outputSchema of [zodLike(output), output]) {
    const entry = catalogEntry({
      name: "list_projects",
      description: "List projects",
      scope: "orka.read",
      schema: zodLike(input),
      outputSchema,
    });
    assert.deepEqual(entry.outputSchema, output);
    assert.deepEqual(entry.inputSchema, input);
  }
});

await test("only prepare_claude_handoff leaves its defaulted inputs optional, as the service's catalog does", () => {
  const inputSchema = (name: string) =>
    catalogEntry(orkaTools.find((tool) => tool.name === name)!).inputSchema as {
      required: string[];
      properties: Record<string, { required: string[] }>;
    };
  assert.deepEqual(inputSchema("prepare_claude_handoff").required, [
    "projectId",
    "goal",
  ]);
  // canShare defaults to false and stays required.
  assert.ok(
    inputSchema("update_permissions").properties.rule.required.includes(
      "canShare",
    ),
  );
});
