export interface ProtocolTool {
  name: string;
  description: string;
  scope: string;
  schema: unknown;
  outputSchema?: unknown;
}

export interface CatalogEntry {
  name: string;
  description: string;
  scope: string;
  inputSchema: unknown;
  outputSchema?: unknown;
}

export const desktopHandoffTools: ReadonlySet<string>;

export function catalogEntry(tool: ProtocolTool): CatalogEntry;
