// Maps an @portable/protocol MCP tool to its desktop connector-tools.json entry.
// Kept separate from update-backend.mjs so the mapping is unit-testable.

// The desktop defines its browser handoff tools itself, in
// plugin_mcp/handoff_tools.rs, so the catalog leaves them out.
export const desktopHandoffTools = new Set(["list_handoffs", "create_handoff"]);

const jsonSchema = (schema, io) =>
  typeof schema?.toJSONSchema === "function"
    ? schema.toJSONSchema({ io })
    : schema;

export function catalogEntry(tool) {
  const entry = {
    name: tool.name,
    description: tool.description,
    scope: tool.scope,
    // As in the service's catalog, prepare_claude_handoff lists its input
    // type, so the session and resource lists it defaults stay optional.
    inputSchema: jsonSchema(
      tool.schema,
      tool.name === "prepare_claude_handoff" ? "input" : "output",
    ),
  };
  // Copy the service's output contract once the protocol exposes one, so the
  // desktop catalog advertises outputSchema for shared tools without editing
  // connector-tools.json by hand. Accepts a zod schema or plain JSON Schema.
  const output = jsonSchema(tool.outputSchema, "output");
  if (output !== undefined && output !== null) entry.outputSchema = output;
  return entry;
}
