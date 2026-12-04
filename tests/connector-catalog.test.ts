import assert from "node:assert/strict";
import test from "node:test";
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
