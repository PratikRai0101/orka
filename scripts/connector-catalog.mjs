// Maps an @portable/protocol MCP tool to its desktop connector-tools.json entry.
// Kept separate from update-backend.mjs so the mapping is unit-testable.

const jsonSchema = (schema) =>
  typeof schema?.toJSONSchema === "function" ? schema.toJSONSchema() : schema;

export function catalogEntry(tool) {
  const entry = {
    name: tool.name,
    description: tool.description,
    scope: tool.scope,
    inputSchema: jsonSchema(tool.schema),
  };
  // Copy the service's output contract once the protocol exposes one, so the
  // desktop catalog advertises outputSchema for shared tools without editing
  // connector-tools.json by hand. Accepts a zod schema or plain JSON Schema.
  const output = jsonSchema(tool.outputSchema);
  if (output !== undefined && output !== null) entry.outputSchema = output;
  return entry;
}
